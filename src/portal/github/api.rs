//! GitHub pull-request API client.
//!
//! The job of this module is to be *honest*: every outcome GitHub can produce maps to a
//! distinct variant, so the caller is never handed a plausible-looking zero in place of a
//! failure. An early version returned `Ok(0)` for any non-2xx response, which meant an expired
//! token or a rate limit rendered as a confident "nothing is waiting for you".

use crate::infoln;
use crate::portal::types::{PrFate, PrRef};
use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, ACCEPT, AUTHORIZATION, RETRY_AFTER, USER_AGENT};
use reqwest::StatusCode;
use serde::Deserialize;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub use crate::portal::types::{
    BotReview, Changes, CheckRollup, PollResponse, PollResult, PrEntry, ReviewState, Reviewer, Rules, Verdict,
};

const AGENT: &str = "githoot";

/// How many search hits the changes-requested GraphQL poll inspects.
///
/// A cap rather than pagination, and it undercounts rather than overcounts: past 100 matching pull
/// requests the extras are simply not seen. Not reachable by the inbox this app exists for, and
/// paginating would trade a real increase in complexity for a case nobody has.
const SEARCH_HITS_CAP: u32 = 100;

/// How many opinionated reviews and pending requests the changes-requested query reads per hit.
///
/// Same undercount-not-overcount trade as `SEARCH_HITS_CAP`: a pull request with more than 20
/// opinionated reviews or 20 pending review requests could be judged on a partial list, which is
/// unreachable by this app's inbox.
const CHANGES_REVIEWS_CAP: u32 = 20;

/// How many review threads a hit is inspected for unresolved Copilot comments.
///
/// Same undercount-not-overcount trade as the caps above: a pull request whose 21st thread is the
/// only open Copilot one is judged on a partial list and stays dark.
///
/// Passed as `0` by the axes with no use for it, which is not a saving to sniff at — this connection
/// multiplies with `SEARCH_HITS_CAP`, so it is the most expensive thing in the document.
const REVIEW_THREADS_CAP: u32 = 20;

/// How many labels a hit is read with. Past 20 the rest are not handed to an agent, which is a
/// shorter list, never a wrong one.
const LABELS_CAP: u32 = 20;

/// The login GitHub's automatic reviewer posts under.
///
/// Copilot reviews by **commenting**: it never approves and never requests changes, so
/// `latestOpinionatedReviews` drops it entirely and `still_on_you` cannot see it at all. An unresolved
/// review thread is the only verdict it leaves behind.
///
/// Matched on the stem, with any `[bot]` suffix trimmed first. REST spells it
/// `copilot-pull-request-reviewer[bot]`; GraphQL's `Bot.login` is not documented to agree, and picking
/// one spelling would be a coin toss that fails silently.
const COPILOT_REVIEWER: &str = "copilot-pull-request-reviewer";

/// Kept well under the 60s poll floor so a stalled request cannot delay the next one.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// GitHub's fallback guidance when it signals a limit without saying for how long:
/// "wait for at least one minute before retrying".
const DEFAULT_RATE_LIMIT_WAIT: Duration = Duration::from_secs(60);

/// Cap on how much of an error body ends up in a log line or tooltip.
const MAX_DETAIL_CHARS: usize = 200;

/// What a success-body parser extracts from a 2xx body.
///
/// The endpoints differ only here: everything about status codes and rate limits is shared,
/// so this is the single seam between them.
struct Parsed {
    /// Whether the signal is present at all — the one field every endpoint can answer.
    present: bool,
    /// Exact match count.
    count: Option<u32>,
    /// The exact items `count` counted, when the endpoint reads its hits one by one. Only the
    /// GraphQL queries do; for a server total whose members were never fetched this is `None` — as
    /// it also is when any counted hit came back without a URL, because a partial list would open
    /// fewer pages than the dot claims. `None` means "fall back to the search page", never "no PRs";
    /// `Some(vec![])` is the confirmed empty.
    prs: Option<Vec<PrEntry>>,
}

/// A success-body parser. A trait object rather than a `fn` pointer because two of them now close
/// over the `copilotReviews` setting.
type BodyParser<'a> = &'a dyn Fn(&str) -> Result<Parsed, String>;

/// Builds the shared HTTP client.
///
/// `reqwest`'s blocking client already defaults to a 30s timeout, but 30s inside a 60s poll
/// loop makes a single stalled request eat half the interval. 10s is plenty for one small
/// JSON GET.
pub fn build_client() -> reqwest::Result<Client> {
    Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
}

/// The GraphQL document behind both axes that judge pull requests by their reviews.
///
/// Search's `review:` qualifier is not a view of the reviews. It is a projection of `reviewDecision`,
/// GitHub's verdict on whether the base branch's *review policy* is satisfied, and a repository with no
/// such policy gets no verdict: `reviewDecision` stays `null` on every pull request, approved or not.
/// Measured on 2026-09-05 across a repository with no required-review rule: 100 of its last 100 pull
/// requests reported `null`, six of them carrying a genuine `APPROVED` review on the head commit, and
/// `review:approved` matched none of them. The PR page still paints its green "Approved" badge, because
/// the page reads the reviews. So this document reads what the page reads: `latestOpinionatedReviews`,
/// one verdict per reviewer, `COMMENTED` already dropped.
///
/// The changes-requested axis needs one list more. Re-requesting a review does not dismiss the reviewer's
/// earlier `CHANGES_REQUESTED` verdict — it only puts a pending request back on them — so the verdict
/// alone cannot tell "still on me" from "handed back". `reviewRequests` can, and Search has no qualifier
/// for it at all. Hence GraphQL for both: the axis's Search query string handed to `search` verbatim, plus
/// the lists needed to judge each hit client-side.
///
/// **The check rollup hangs off the pull request, never off `commits(last:1)`.** Resolving a
/// `PullRequestCommit` needs the App's **Contents: read** — read access to every line of source in
/// every installed repo, to power a tray icon — which this App deliberately does not request. That
/// detour left the merge-ready axis dead from 1.7.0 to 1.10.0, failing every poll with
/// `{"type":"FORBIDDEN","path":["search","nodes",0,"commits","nodes",0]}`. The rollup itself costs
/// nothing: the App still holds Checks: read and Commit statuses: read. It is read for *display*
/// only and never decides a count, which is why a refusal on it degrades one field instead of
/// failing the poll — see `DEGRADABLE_FIELDS`.
///
/// `rateLimit` is free — GitHub does not charge a query for asking what it cost — and it is the only
/// way to turn "three of these per cycle is probably fine" into a number. See `RateLimit`.
const PR_REVIEWS_DOCUMENT: &str = "\
query($q:String!,$hits:Int!,$reviews:Int!,$labels:Int!,$copilot:Boolean!,$also:String!,$withAlso:Boolean!){\
  rateLimit{limit cost remaining}\
  search(query:$q,type:ISSUE,first:$hits){nodes{...Pr}}\
  also: search(query:$also,type:ISSUE,first:10) @include(if:$withAlso){nodes{...Pr}}\
}\
fragment Pr on PullRequest{\
  id url title number isDraft isInMergeQueue updatedAt mergeable headRefName additions deletions changedFiles \
  labels(first:$labels){nodes{name}}\
  repository{nameWithOwner}\
  author{login}\
  statusCheckRollup{state}\
  latestOpinionatedReviews(first:$reviews){nodes{state author{login}}}\
  reviewRequests(first:$reviews){nodes{requestedReviewer{__typename ...on User{login} ...on Team{slug}}}}\
  reviewThreads(first:0) @include(if:$copilot){totalCount}\
  copilotReviews: reviews(last:$reviews,states:[COMMENTED]) @include(if:$copilot){nodes{isCopilotCodeReview author{login}}}\
}";

/// Polls the user's own pull requests where a reviewer requested changes and the work is *still on them*.
///
/// `query` is the same Search query string the other axes use, handed to GraphQL's `search` verbatim, so
/// the server-side filter is unchanged and only the client-side intersection is new.
///
/// No `If-None-Match`: GraphQL is a POST and does not answer `304`.
pub fn poll_changes_requested(client: &Client, graphql_url: &str, token: &str, query: &str, rules: Rules) -> PollResponse {
    poll_reviewed(
        client,
        graphql_url,
        token,
        query,
        &|body| parse_reviewed(body, |pr| work_required(pr, rules)),
        rules.bot_comments,
    )
}

/// Polls the pull requests waiting on the user's review.
///
/// The one axis with no client-side rule: `review-requested:@me` is a real server-side filter, so
/// every hit counts and the query string alone decides the number.
///
/// It read `total_count` off REST Search until 1.17.0. A total is a number with no members, and the
/// PR page has to name the pull requests behind the bar, which no total ever could. The query string
/// is handed to `search` unchanged, so the count does not move — except that it now shares the other
/// two axes' cap: past `SEARCH_HITS_CAP` matches the extras are not seen. That undercounts rather
/// than overcounts, and is unreachable by the inbox this app exists for.
///
/// `also` is the override search: review requests carrying the `githoot` label, whoever wrote them.
/// Its hits count here too, each pull request once (see `merge_also`).
pub fn poll_review_requested(
    client: &Client,
    graphql_url: &str,
    token: &str,
    query: &str,
    also: Option<&str>,
) -> PollResponse {
    // No threads: Copilot's comments on a pull request are its author's work, never its reviewer's.
    let every_hit: BodyParser = &|body| parse_reviewed(body, |_| true);
    poll_reviewed_all(client, graphql_url, token, query, also, &[every_hit], false)
        .pop()
        .expect("one parser, one answer")
}

/// Polls the user's own open pull requests and counts the ones a reviewer approved.
///
/// `query` must *not* carry `review:approved`: that qualifier is the `reviewDecision` projection this
/// axis exists to get away from (see `PR_REVIEWS_DOCUMENT`). The server narrows to the user's open,
/// non-draft pull requests; `approved` judges each hit by its reviews.
pub fn poll_approved(client: &Client, graphql_url: &str, token: &str, query: &str, rules: Rules) -> PollResponse {
    poll_reviewed(
        client,
        graphql_url,
        token,
        query,
        &|body| parse_reviewed(body, |pr| approved(pr, rules)),
        rules.bot_comments,
    )
}

/// Polls your own open pull requests once for both the green and the amber bar, in that order.
///
/// Their requests are identical whenever their queries are (see `searches` in the portal), so asking
/// once and judging the hits twice gives each bar exactly the answer its own request would have, at
/// half the cost of the most expensive request this app sends.
pub fn poll_approved_and_changes_requested(
    client: &Client,
    graphql_url: &str,
    token: &str,
    query: &str,
    rules: Rules,
) -> [PollResponse; 2] {
    let green: BodyParser = &|body| parse_reviewed(body, |pr| approved(pr, rules));
    let amber: BodyParser = &|body| parse_reviewed(body, |pr| work_required(pr, rules));
    let [green, amber]: [PollResponse; 2] = poll_reviewed_all(client, graphql_url, token, query, None, &[green, amber], rules.bot_comments)
        .try_into()
        .expect("two parsers, two answers");
    [green, amber]
}

/// The shared GraphQL request behind every axis: same document, same variables, one parser apiece.
fn poll_reviewed(
    client: &Client,
    graphql_url: &str,
    token: &str,
    query: &str,
    parse_ok: BodyParser,
    threads: bool,
) -> PollResponse {
    poll_reviewed_all(client, graphql_url, token, query, None, &[parse_ok], threads)
        .pop()
        .expect("one parser, one answer")
}

/// [`poll_reviewed`] for several bars judging one request's hits.
fn poll_reviewed_all(
    client: &Client,
    graphql_url: &str,
    token: &str,
    query: &str,
    also: Option<&str>,
    parsers: &[BodyParser],
    copilot: bool,
) -> Vec<PollResponse> {
    let first = serde_json::json!({ "query": PR_REVIEWS_DOCUMENT, "variables": search_variables(query, copilot, also) });
    let (status, headers, body) = match post(client.post(graphql_url).json(&first), token) {
        Ok(answer) => answer,
        Err(why) => return failed(parsers, &why),
    };
    let poll_interval = header_u64(&headers, "x-poll-interval").map(Duration::from_secs);
    let body = if also.is_some() { merge_also(&body) } else { body };

    // The second step only follows a clean first answer. Anything else is judged as it stands, and
    // says exactly what it always did.
    let body = if copilot && status.is_success() {
        match with_copilot_threads(client, graphql_url, token, body) {
            Ok(body) => body,
            Err(ThreadsFailed::Answered(answer)) => {
                let (status, headers, body) = *answer;
                return classify_all(status, &headers, &body, unix_now(), parsers)
                    .into_iter()
                    .map(|result| PollResponse { result, poll_interval })
                    .collect();
            }
            Err(ThreadsFailed::Unusable(why)) => return failed(parsers, &why),
        }
    } else {
        body
    };

    classify_all(status, &headers, &body, unix_now(), parsers)
        .into_iter()
        .map(|result| PollResponse { result, poll_interval })
        .collect()
}

// ─── What became of a pull request ───────────────────────────────────────────

/// How many pull requests one fates request asks about. Each is a small aliased lookup; this keeps the
/// query well under GitHub's node limits.
const FATES_PER_REQUEST: usize = 50;

/// The GraphQL request asking what became of `prs`: one aliased `repository { pullRequest }` lookup
/// per pull request, every value a variable so nothing in a repository name is spliced into the query.
pub fn fates_request(prs: &[PrRef]) -> serde_json::Value {
    let mut params = Vec::new();
    let mut lookups = Vec::new();
    let mut variables = serde_json::Map::new();
    for (i, pr) in prs.iter().enumerate() {
        let (owner, name) = pr.repo.split_once('/').unwrap_or(("", pr.repo.as_str()));
        params.push(format!("$o{i}: String!, $n{i}: String!, $k{i}: Int!"));
        lookups.push(format!("p{i}: repository(owner: $o{i}, name: $n{i}) {{ pullRequest(number: $k{i}) {{ state headRefOid }} }}"));
        variables.insert(format!("o{i}"), owner.into());
        variables.insert(format!("n{i}"), name.into());
        variables.insert(format!("k{i}"), pr.number.into());
    }
    let query = format!("query({}) {{ {} }}", params.join(", "), lookups.join(" "));
    serde_json::json!({ "query": query, "variables": variables })
}

/// Reads a fates answer. A lookup that came back empty (deleted, or no access) is `Unknown`, never an
/// error for the rest. A body with no `data` at all is an error.
pub fn parse_fates(body: &str, prs: &[PrRef]) -> Result<Vec<(PrRef, PrFate)>, String> {
    let answer: serde_json::Value = serde_json::from_str(body).map_err(|e| format!("unreadable answer: {e}"))?;
    let Some(data) = answer.get("data").filter(|d| d.is_object()) else {
        let why = answer["errors"][0]["message"].as_str().unwrap_or("no data in the answer");
        return Err(why.to_string());
    };
    Ok(prs
        .iter()
        .enumerate()
        .map(|(i, pr)| {
            let node = &data[format!("p{i}")]["pullRequest"];
            let fate = match (node["state"].as_str(), node["headRefOid"].as_str()) {
                (Some("MERGED"), Some(head)) if !head.is_empty() => PrFate::Merged { head: head.to_string() },
                (Some("CLOSED"), _) => PrFate::Closed,
                (Some("OPEN"), _) => PrFate::Open,
                _ => PrFate::Unknown,
            };
            (pr.clone(), fate)
        })
        .collect())
}

/// Asks GitHub what became of `prs`, `FATES_PER_REQUEST` at a time.
pub fn ask_fates(client: &Client, graphql_url: &str, token: &str, prs: &[PrRef]) -> Result<Vec<(PrRef, PrFate)>, String> {
    let mut out = Vec::new();
    for chunk in prs.chunks(FATES_PER_REQUEST) {
        let (status, _, body) = post(client.post(graphql_url).json(&fates_request(chunk)), token)?;
        if !status.is_success() {
            return Err(describe(status, &body));
        }
        out.extend(parse_fates(&body, chunk)?);
    }
    Ok(out)
}

/// A raw answer: status, headers and body.
type Answer = (StatusCode, HeaderMap, String);

/// Reads the threads `copilot_thread_ids` picks out of `body` and splices them in. No pull request
/// needing them means no second request at all.
///
fn with_copilot_threads(
    client: &Client,
    graphql_url: &str,
    token: &str,
    body: String,
) -> Result<String, ThreadsFailed> {
    let ids = copilot_thread_ids(&body);
    if ids.is_empty() {
        return Ok(body);
    }
    let second = serde_json::json!({
        "query": PR_THREADS_DOCUMENT,
        "variables": { "ids": ids, "threads": REVIEW_THREADS_CAP },
    });
    let (status, headers, threads) =
        post(client.post(graphql_url).json(&second), token).map_err(ThreadsFailed::Unusable)?;
    if !status.is_success() {
        return Err(ThreadsFailed::Answered(Box::new((status, headers, threads))));
    }
    splice_threads(&body, &threads).map_err(ThreadsFailed::Unusable)
}

/// Why the second request could not complete the first answer.
enum ThreadsFailed {
    /// It was answered, but not with a success (a 401, a rate limit, a 5xx): classified like any other
    /// answer, so it says the same as it would have on the first request.
    Answered(Box<Answer>),
    /// It could not be sent, or its answer could not be used.
    Unusable(String),
}

/// The same failure for every bar that shared a request.
fn failed(parsers: &[BodyParser], why: &str) -> Vec<PollResponse> {
    parsers
        .iter()
        .map(|_| PollResponse { result: PollResult::Transient(why.to_string()), poll_interval: None })
        .collect()
}

/// Shared request/response plumbing.
///
/// No conditional request. `If-None-Match` existed for `/notifications`, the one endpoint that
/// answered `304`; GraphQL is a POST and never does, so the whole ETag path went with the
/// notification feature in 2.0.0.
/// Sends one request and returns its answer, logging what it cost.
///
/// `Err` is a transport failure, which carries no headers and so no interval to learn from.
fn post(request: reqwest::blocking::RequestBuilder, token: &str) -> Result<Answer, String> {
    let response = request
        .header(ACCEPT, "application/vnd.github+json")
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header(USER_AGENT, AGENT)
        .send()
        .map_err(|e| format!("request failed: {e}"))?;
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.text().unwrap_or_default();
    log_rate_limit(&body);
    Ok((status, headers, body))
}

// ─── The changes-requested payload ────────────────────────────────────────────
//
// Every level is optional or lenient on purpose. GraphQL is free to answer with partial `data`
// alongside `errors`, and a node the token cannot fully see comes back with fields missing rather
// than as a failure. Each such hole is read as "no evidence this was handed back", which keeps the
// bar lit — see `still_on_you` for why that direction is the safe one.

#[derive(Debug, Deserialize)]
struct GraphQlResponse {
    #[serde(default)]
    data: Option<GraphQlData>,
    #[serde(default)]
    errors: Vec<GraphQlError>,
}

/// One GraphQL error, read for its `message` and its `path`.
///
/// `path` names the response node the error applies to, and it is what tells "this one hit lost one
/// display field" from "the query broke". Segments mix field names and array indices, so it is a
/// `serde_json::Value` list rather than a list of strings:
/// `["search","nodes",3,"statusCheckRollup"]`.
///
/// GitHub also sends a `type` (`FORBIDDEN`, `RATE_LIMITED`, …). It is deliberately not read: the
/// decision below is about *what was refused*, not about why, and a rate limit that happened to land
/// on a degradable field is still a poll worth keeping. `serde` ignores unknown fields.
#[derive(Debug, Deserialize)]
struct GraphQlError {
    message: String,
    #[serde(default)]
    path: Option<Vec<serde_json::Value>>,
}

impl GraphQlError {
    /// The message and, when GitHub gave one, where it struck (`search.nodes.0.reviewRequests`), so
    /// the log names the refused field and not only the generic message.
    fn described(&self) -> String {
        match self.path.as_deref() {
            Some(path) if !path.is_empty() => {
                let at = path
                    .iter()
                    .map(|p| p.as_str().map_or_else(|| p.to_string(), str::to_string))
                    .collect::<Vec<_>>()
                    .join(".");
                format!("{} at {at}", self.message)
            }
            _ => self.message.clone(),
        }
    }
}

/// Fields a refusal may cost without costing the poll.
///
/// Every one of them is *display only*: nothing here decides whether a hit counts, so degrading it to
/// unknown changes a line of the page and nothing on the icon. An allowlist rather than a heuristic,
/// so no field the count depends on can drift into being silently non-fatal — the reason it is
/// spelled out rather than derived is that the opposite mistake, a whole poll failing on one
/// unreadable field, froze the merge-ready axis from 1.7.0 to 1.10.0.
///
/// `requestedReviewer` is a team the GitHub App may not read without the org's "Members: read".
/// The judges only ever match `User` requests, so a team that drops out costs the card a pending
/// reviewer and nothing else.
const DEGRADABLE_FIELDS: [&str; 5] = ["statusCheckRollup", "author", "title", "repository", "requestedReviewer"];

/// Whether `error` costs one hit one field rather than the whole poll.
///
/// True only when the path both descends into an individual search hit (`search` or `also`, `nodes`,
/// an index) **and** ends at a named degradable field. A refusal at `search` or `search.nodes` is the whole page
/// being denied, and an error with no path at all cannot be attributed to any hit — both stay fatal,
/// because reporting a confident zero is the one thing this module refuses to do.
fn is_degradable(error: &GraphQlError) -> bool {
    let Some(path) = error.path.as_deref() else { return false };
    let [first, second, third, rest @ ..] = path else { return false };
    if !matches!(first.as_str(), Some("search" | "also")) || second.as_str() != Some("nodes") || !third.is_number() {
        return false;
    }
    rest.last().and_then(|s| s.as_str()).is_some_and(|f| DEGRADABLE_FIELDS.contains(&f))
}

/// What the query cost and what is left, when GitHub answered the `rateLimit` field.
///
/// Logged rather than acted on. Three of these documents per cycle is an arithmetic guess until it is
/// a measurement, and the guess is not trustworthy: the obvious reading of GitHub's scoring says the
/// two-axis load already exceeded the ceiling, and it plainly did not. So the number is written to
/// `log.txt` at info and read there.
#[derive(Debug, Deserialize)]
struct RateLimit {
    limit: Option<u32>,
    cost: Option<u32>,
    remaining: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphQlData {
    search: SearchConnection,
    #[serde(default)]
    rate_limit: Option<RateLimit>,
}

#[derive(Debug, Deserialize)]
struct SearchConnection {
    nodes: Vec<Option<PullRequestNode>>,
}

/// A search hit. Every field is `Option` because a node that is not a pull request matches the
/// inline fragment with an empty object — `is:pr` should prevent that, but the type system is a
/// cheaper guarantee than the query string — and because a node the token cannot fully see comes back
/// with fields missing rather than as a failure.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRequestNode {
    id: Option<String>,
    /// The PR's own web page. `Option` for the same lenience as everything else here: a hole
    /// in the payload must degrade the menu entry (fall back to the search page), not the count.
    url: Option<String>,
    title: Option<String>,
    number: Option<u64>,
    /// Absent is not a draft. The opposite default would mark every hit with a payload hole as a
    /// draft, which is a claim about the PR rather than an admission of ignorance.
    #[serde(default)]
    is_draft: bool,
    /// Queued to merge. Absent is not queued, for the same reason as `is_draft`. See `approved`.
    #[serde(default)]
    is_in_merge_queue: bool,
    updated_at: Option<String>,
    /// `MERGEABLE`, `CONFLICTING` or `UNKNOWN`. Computed lazily by GitHub: it answers `UNKNOWN`
    /// until something asks, and asking is what starts the computation, so a cold poll sees
    /// `UNKNOWN` and the next one sees the truth. Only `CONFLICTING` is ever treated as a conflict
    /// — see `is_conflicting`.
    mergeable: Option<String>,
    /// The pull request's branch by name. On a fork it lives on the fork, which is why
    /// Agents fetches `head_ref` instead and this is only for saying.
    head_ref_name: Option<String>,
    additions: Option<u64>,
    deletions: Option<u64>,
    changed_files: Option<u64>,
    labels: Option<LabelConnection>,
    repository: Option<Repository>,
    author: Option<Author>,
    status_check_rollup: Option<StatusCheckRollup>,
    latest_opinionated_reviews: Option<ReviewConnection>,
    review_requests: Option<RequestConnection>,
    /// `None` for the axes that ask for `first: 0`, which is the same as "no open threads".
    review_threads: Option<ThreadConnection>,
}

#[derive(Debug, Deserialize)]
struct LabelConnection {
    nodes: Vec<Option<Label>>,
}

#[derive(Debug, Deserialize)]
struct Label {
    name: String,
}

#[derive(Debug, Deserialize)]
struct ThreadConnection {
    /// Absent in the first request, which asks only for `totalCount`; see `PR_THREADS_DOCUMENT`.
    #[serde(default)]
    nodes: Vec<Option<ReviewThread>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewThread {
    is_resolved: Option<bool>,
    /// The thread points at a line that has since changed. GitHub's own UI hides these.
    is_outdated: Option<bool>,
    comments: Option<CommentConnection>,
}

#[derive(Debug, Deserialize)]
struct CommentConnection {
    nodes: Vec<Option<Comment>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Comment {
    /// `None` for a comment whose author has since been deleted.
    author: Option<Author>,
    /// GitHub's own word that Copilot wrote it. Absent from older payloads, hence the login fallback.
    #[serde(default)]
    is_copilot_code_review: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    name_with_owner: String,
}

#[derive(Debug, Deserialize)]
struct StatusCheckRollup {
    state: String,
}

#[derive(Debug, Deserialize)]
struct ReviewConnection {
    nodes: Vec<Option<Review>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Review {
    state: String,
    /// `None` for a review whose author has since been deleted.
    author: Option<Author>,
}

#[derive(Debug, Deserialize)]
struct Author {
    login: String,
}

#[derive(Debug, Deserialize)]
struct RequestConnection {
    nodes: Vec<Option<ReviewRequest>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewRequest {
    requested_reviewer: Option<RequestedReviewer>,
}

#[derive(Debug, Deserialize)]
struct RequestedReviewer {
    #[serde(rename = "__typename")]
    typename: String,
    /// Present for a `User`; absent for a `Team`, which is the whole reason `typename` is read.
    login: Option<String>,
    /// A team's own handle. Read only so the page can name who is being waited on; `still_on_you`
    /// still cannot match a team, because a slug is not a login.
    slug: Option<String>,
}

/// Whether this pull request is still waiting on *you* rather than on a reviewer.
///
/// The rule: a pending review request from someone who actually requested changes means you handed it
/// back. A pending request from anyone else does not — adding a fresh reviewer while the original
/// blocker's objection stands leaves the work with you.
///
/// The remaining fallback returns `true`, i.e. keeps the bar lit: a pending *team* request cannot be
/// matched against a blocker's login, and erring that way keeps work you owe someone visible rather
/// than hiding it. A lit bar that should be dark costs a glance; a dark bar that should be lit is the
/// failure this whole module is written to avoid.
fn still_on_you(pr: &PullRequestNode) -> bool {
    let blockers: Vec<&str> = pr
        .latest_opinionated_reviews
        .iter()
        .flat_map(|c| c.nodes.iter().flatten())
        .filter(|review| review.state == "CHANGES_REQUESTED")
        .filter_map(|review| review.author.as_ref().map(|a| a.login.as_str()))
        .collect();

    // Nobody's objection stands, so nothing is on you by this half of the rule.
    //
    // This used to return `true`. The query was `review:changes_requested`, so GitHub had already
    // vouched that every hit carried an objection, and an empty blocker list meant we could not *see*
    // it — a deleted account, or a list truncated by the cap — where trusting the server beat trusting
    // our own reading. That premise is gone: the query now asks for every open pull request of yours,
    // because `mergeable` is not a search qualifier, so an empty list is the ordinary case and no
    // longer evidence of anything. Same stance `approved` has always taken about an empty review list.
    if blockers.is_empty() {
        return false;
    }

    let handed_back = pr
        .review_requests
        .iter()
        .flat_map(|c| c.nodes.iter().flatten())
        .filter_map(|request| request.requested_reviewer.as_ref())
        // A pending *team* request has no login to match. Resolving membership would cost extra
        // requests and org-level permissions to settle a case that barely occurs, since re-requesting
        // a review re-requests the individual. Treated as "not handed back".
        .filter(|reviewer| reviewer.typename == "User")
        .filter_map(|reviewer| reviewer.login.as_deref())
        .any(|login| blockers.contains(&login));

    !handed_back
}

/// Whether GitHub has definitely said the head branch conflicts with the base.
///
/// `UNKNOWN` and a missing field both read as "no conflict known", never as a conflict. GitHub
/// computes `mergeable` lazily and answers `UNKNOWN` until something asks; asking is what starts the
/// computation, so a cold poll sees `UNKNOWN` and the next cycle sees the answer. Counting `UNKNOWN`
/// would light the bar on every freshly pushed pull request and clear it a minute later, which is the
/// cry-wolf this whole axis is written to avoid. Undercounting for one cycle is the cheaper error.
fn is_conflicting(pr: &PullRequestNode) -> bool {
    pr.mergeable.as_deref() == Some("CONFLICTING")
}

/// Whether `login` is GitHub's automatic reviewer, however the API spelled it.
fn is_copilot(login: &str) -> bool {
    login.strip_suffix("[bot]").unwrap_or(login).eq_ignore_ascii_case(COPILOT_REVIEWER)
}

/// How many of Copilot's review threads are still open on this pull request.
///
/// Resolved threads are done, and **outdated** ones point at a line that has since changed — GitHub's
/// own UI hides those, and keeping the bar amber for a comment on code that no longer exists is the
/// cry-wolf this axis is written to avoid. The cost is that pushing something unrelated can outdate a
/// thread you never read, and the bar goes quiet on it; erring quiet is the direction chosen
/// everywhere else here.
///
/// Only the thread's **first** comment is fetched, because that is the one that started it: a human
/// replying to Copilot does not make the thread theirs.
fn copilot_unresolved(pr: &PullRequestNode) -> u32 {
    pr.review_threads
        .iter()
        .flat_map(|c| c.nodes.iter().flatten())
        .filter(|thread| thread.is_resolved != Some(true) && thread.is_outdated != Some(true))
        .filter(|thread| {
            thread
                .comments
                .iter()
                .flat_map(|c| c.nodes.iter().flatten())
                .any(|comment| {
                    comment.is_copilot_code_review == Some(true)
                        || comment.author.as_ref().is_some_and(|author| is_copilot(&author.login))
                })
        })
        .count() as u32
}

/// Whether anybody is attached to this pull request.
///
/// A pending request means someone is waiting to review; a standing opinionated review means someone
/// already has. Either way a person is engaged, which is what turns a conflict from your own untidy
/// branch into work you owe somebody.
fn has_active_reviewers(pr: &PullRequestNode) -> bool {
    let reviewed = pr.latest_opinionated_reviews.iter().flat_map(|c| c.nodes.iter().flatten()).count();
    let requested = pr.review_requests.iter().flat_map(|c| c.nodes.iter().flatten()).count();
    reviewed + requested > 0
}

/// Whether somebody is waiting on this pull request, as the amber bar's reviewer rule asks it.
///
/// A conflict or a red build on a pull request nobody is attached to blocks nobody and is yours to deal
/// with whenever; with a reviewer waiting it is work you owe them, the same situation a standing
/// `CHANGES_REQUESTED` describes. The rule is amber's own and standalone: switched off, both count on
/// any pull request of yours.
fn waited_on(pr: &PullRequestNode, rules: Rules) -> bool {
    !rules.amber_need_reviewer || has_active_reviewers(pr)
}

/// Whether this pull request needs work from its author before a reviewer can move.
///
/// A reviewer's objection still standing against it (`still_on_you`), or, while somebody is waiting on
/// it (`waited_on`), a merge conflict or failed checks, or open comments from the automatic reviewer.
/// The bar used to be only the first, and its query said so server-side; it now asks for every open
/// pull request of yours and decides here, because `mergeable` is not a search qualifier.
/// Each reason after the first can be switched off (`Rules`), and off means ignored: not work here,
/// and not a veto on `approved` either, so the two bars stay disjoint.
///
/// Failed checks used to count only once approved, and a requested reviewer sat in front of a red
/// build with the bar dark. Now they draw the conflict's line. Drafts reach here only when the amber
/// bar's own draft rule is off; then a draft is judged like any pull request.
fn work_required(pr: &PullRequestNode, rules: Rules) -> bool {
    still_on_you(pr)
        || (rules.conflicts && is_conflicting(pr) && waited_on(pr, rules))
        || (rules.bot_comments && copilot_unresolved(pr) > 0)
        || (rules.failed_checks && checks_failed(pr) && waited_on(pr, rules))
}

/// Whether the head's checks definitely failed: a rollup of `FAILURE` or `ERROR`. Pending, no
/// rollup at all (no checks configured, or a refusal degraded away) and a state this version has
/// never heard of are not failures, for the reason `CheckRollup::Unknown` gives: painting them red
/// would invent a problem.
fn checks_failed(pr: &PullRequestNode) -> bool {
    matches!(pr.status_check_rollup.as_ref().map(|r| r.state.as_str()), Some("FAILURE" | "ERROR"))
}

/// Whether the head's checks are still running: a rollup of `PENDING`. Not good news yet, so the green
/// bar waits for them, and not work either. `EXPECTED` (a required check that has never reported) is
/// not counted as running, or a check nobody configured to report could hold an approval back forever.
fn checks_running(pr: &PullRequestNode) -> bool {
    pr.status_check_rollup.as_ref().is_some_and(|r| r.state == "PENDING")
}

/// Somebody approved it and nobody's objection stands: the reviews half of the green bar.
fn has_approval(pr: &PullRequestNode) -> bool {
    let mut any_approved = false;
    for review in pr.latest_opinionated_reviews.iter().flat_map(|c| c.nodes.iter().flatten()) {
        match review.state.as_str() {
            "CHANGES_REQUESTED" => return false,
            "APPROVED" => any_approved = true,
            _ => {}
        }
    }
    any_approved
}

/// Whether a reviewer approved this pull request and nobody's objection stands against it.
///
/// The rule: at least one `APPROVED` among the latest opinionated reviews, and no `CHANGES_REQUESTED`.
/// The veto is what keeps this axis and the changes-requested one disjoint now that neither is filtered
/// server-side, and it is GitHub's own precedence: one reviewer's yes does not outrank another's no.
/// Approvals on a superseded commit count — the PR page shows them, and this bar reports news, it does
/// not gate a merge.
///
/// The fallback direction is the *opposite* of `still_on_you`'s. That predicate narrows a list the server
/// already vouched for, so a hole in the payload leaves the bar lit. This one is the only filter there
/// is: the server hands over every open pull request, and a missing or empty review list is simply no
/// evidence of approval. Lighting a green bar over a PR nobody approved would be the false claim.
fn approved(pr: &PullRequestNode, rules: Rules) -> bool {
    // In the merge queue it is already on its way in, so there is no news left to tell. A hard rule,
    // not one of `Rules`: nobody wants a bar asking them to merge what is being merged.
    if pr.is_in_merge_queue {
        return false;
    }
    // Anything that puts the pull request on the work-required bar takes it off this one, so the two
    // never light for the same PR. Work before news, and the approval is still there to be told about
    // the moment you deal with it. The conflict veto needs no `has_active_reviewers` check of its own:
    // a pull request cannot be approved without a review, so anything reaching it already has one.
    //
    // Failed checks veto it the same way: an approved pull request whose CI is red is work, and the
    // amber bar carries it (see `work_required`), with the approval still on its card. Checks still
    // running hold it back too, on neither bar: it is not good news until they pass.
    if (rules.conflicts && is_conflicting(pr))
        || (rules.bot_comments && copilot_unresolved(pr) > 0)
        || (rules.failed_checks && checks_failed(pr))
        || (rules.running_checks && checks_running(pr))
    {
        return false;
    }
    has_approval(pr)
}

/// Builds the page's view of one hit, or `None` when it has no URL.
///
/// `None` is the *only* rejection, and it is what makes `parse_reviewed`'s `collect()` poison the
/// whole list on one hole. Every other field is allowed to be missing, because the page can say
/// "unknown" and the icon cannot.
fn entry_from(node: &PullRequestNode) -> Option<PrEntry> {
    let verdicts = node
        .latest_opinionated_reviews
        .iter()
        .flat_map(|c| c.nodes.iter().flatten())
        .filter_map(|review| {
            let state = match review.state.as_str() {
                "APPROVED" => ReviewState::Approved,
                "CHANGES_REQUESTED" => ReviewState::ChangesRequested,
                // `latestOpinionatedReviews` drops `COMMENTED` already; anything else is a state
                // this version has never heard of and has no row to put it in.
                _ => return None,
            };
            Some(Verdict { login: review.author.as_ref()?.login.clone(), state })
        })
        .collect();

    let pending = node
        .review_requests
        .iter()
        .flat_map(|c| c.nodes.iter().flatten())
        .filter_map(|request| request.requested_reviewer.as_ref())
        .filter_map(|reviewer| match reviewer.typename.as_str() {
            "User" => reviewer.login.clone().map(Reviewer::User),
            "Team" => reviewer.slug.clone().map(Reviewer::Team),
            _ => None,
        })
        .collect();

    Some(PrEntry {
        id: node.id.clone(),
        url: node.url.clone()?,
        title: node.title.clone(),
        repo: node.repository.as_ref().map(|r| r.name_with_owner.clone()),
        number: node.number,
        author: node.author.as_ref().map(|a| a.login.clone()),
        updated_at: node.updated_at.clone(),
        is_draft: node.is_draft,
        conflicting: is_conflicting(node),
        bot_review: match copilot_unresolved(node) {
            0 => None,
            unresolved => Some(BotReview { name: "Copilot".to_string(), unresolved }),
        },
        checks: node
            .status_check_rollup
            .as_ref()
            .map_or(CheckRollup::Unknown, |r| CheckRollup::from_state(&r.state)),
        verdicts,
        pending,
        branch: node.head_ref_name.clone(),
        head_ref: node.number.map(|n| format!("refs/pull/{n}/head")),
        labels: node.labels.iter().flat_map(|c| c.nodes.iter().flatten()).map(|l| l.name.clone()).collect(),
        // All three or nothing: a size missing a part would be a wrong size.
        changes: match (node.additions, node.deletions, node.changed_files) {
            (Some(additions), Some(deletions), Some(files)) => Some(Changes { additions, deletions, files }),
            _ => None,
        },
    })
}

/// Shared body of the two GraphQL parsers: one `PR_REVIEWS_DOCUMENT` answer, one predicate per axis.
///
/// GraphQL answers `200 OK` and puts failures in an `errors` array, so `classify_with` cannot see them
/// from the status line. A parser that read only `data` would turn any such failure into a confident
/// **zero** — a dark bar meaning "the request broke". Errors are therefore checked before anything else
/// and surface as `Err`, which becomes `Transient`, which leaves the previous count standing.
fn parse_reviewed(body: &str, keep: impl Fn(&PullRequestNode) -> bool) -> Result<Parsed, String> {
    let response: GraphQlResponse =
        serde_json::from_str(body).map_err(|e| format!("unparseable PR review payload: {e}"))?;

    // Split before anything else. An error that cost one hit one display field leaves a perfectly
    // good answer behind, and failing on it would freeze the bar at its last count forever — the
    // failure that killed the merge-ready axis for four releases. Everything else is still fatal.
    let (degradable, fatal): (Vec<_>, Vec<_>) =
        response.errors.iter().partition(|e| is_degradable(e));
    if !fatal.is_empty() {
        let joined = fatal.iter().map(|e| e.described()).collect::<Vec<_>>().join("; ");
        return Err(format!("GraphQL reported an error: {joined}"));
    }
    if !degradable.is_empty() {
        // Once per poll, not once per hit: a token that cannot read the rollup cannot read it on any
        // of a hundred hits, and a hundred identical lines would bury the log this exists to serve.
        infoln!(
            "{} pull request field(s) unreadable, shown as unknown: {}",
            degradable.len(),
            truncate(degradable[0].message.trim(), MAX_DETAIL_CHARS)
        );
    }

    let data = response
        .data
        .ok_or_else(|| "GraphQL answered with neither data nor errors".to_string())?;

    let counted: Vec<&PullRequestNode> =
        data.search.nodes.iter().flatten().filter(|pr| keep(pr)).collect();
    let count = counted.len() as u32;
    // All-or-nothing: a counted hit without a URL would make the menu entry open fewer pages
    // than the dot claims, so one hole sends the whole click to the search-page fallback.
    let prs: Option<Vec<PrEntry>> = counted.iter().map(|pr| entry_from(pr)).collect();
    Ok(Parsed { present: count > 0, count: Some(count), prs })
}

/// Maps one HTTP response onto a `PollResult`.
///
/// Pure on purpose — `now` is injected rather than read from the clock — so every branch below
/// is unit-testable without a network or a fixture server. All of the historical bugs lived
/// here, so this is where the tests point.
///
/// The status handling is shared by both endpoints and only the success-body parser differs,
/// via `parse_ok`. Duplicating this for search would mean two copies of the 304-before-non-2xx
/// ordering and the rate-limit precedence — i.e. two places for the original bug to come back.
fn classify_with(
    status: StatusCode,
    headers: &HeaderMap,
    body: &str,
    now: u64,
    parse_ok: BodyParser,
) -> PollResult {
    // Never transient: a rejected token stays rejected until it is replaced.
    if status == StatusCode::UNAUTHORIZED {
        return PollResult::Unauthorized;
    }

    if status == StatusCode::FORBIDDEN || status == StatusCode::TOO_MANY_REQUESTS {
        return match rate_limit_wait(headers, body, now) {
            Some(retry_after) => PollResult::RateLimited { retry_after },
            // A 403 with no rate-limit signal is a different animal — most likely the token
            // lacks the scope or permission the endpoint needs. Backing off will not help, but
            // claiming there is nothing pending is still the one unacceptable answer.
            None => PollResult::Transient(describe(status, body)),
        };
    }

    if !status.is_success() {
        return PollResult::Transient(describe(status, body));
    }

    match parse_ok(body) {
        Ok(parsed) => PollResult::Fresh {
            present: parsed.present,
            count: parsed.count,
            prs: parsed.prs,
        },
        Err(why) => PollResult::Transient(why),
    }
}

/// Logs what one request cost and what is left, once per request however many bars judge it.
///
/// Read apart from the parsers for exactly that reason: logged from each, a shared answer would
/// read as two requests, and this line is how the cost of polling gets measured.
fn log_rate_limit(body: &str) {
    let Ok(GraphQlResponse { data: Some(data), .. }) = serde_json::from_str::<GraphQlResponse>(body) else {
        return;
    };
    if let Some(limit) = &data.rate_limit {
        infoln!(
            "GraphQL rate limit: cost {}, {} of {} remaining",
            limit.cost.map_or_else(|| "?".to_string(), |v| v.to_string()),
            limit.remaining.map_or_else(|| "?".to_string(), |v| v.to_string()),
            limit.limit.map_or_else(|| "?".to_string(), |v| v.to_string()),
        );
    }
}

/// The second request: the review threads of the pull requests that can have an open Copilot thread.
///
/// Threads are the only place GitHub keeps whether a finding is still open (`isResolved`), and they
/// are by far the most expensive thing to read: 20 threads under each of 100 hits made up 20 of the
/// 24 points the own-PR search cost, every minute, whether Copilot ever looked at a pull request or
/// not. So the first request only says *where* threads are worth reading (`copilotReviews` and the
/// thread count) and this one reads them for those pull requests alone. See `copilot_thread_ids`.
const PR_THREADS_DOCUMENT: &str = "\
query($ids:[ID!]!,$threads:Int!){\
  rateLimit{limit cost remaining}\
  nodes(ids:$ids){...on PullRequest{\
    id reviewThreads(first:$threads){nodes{isResolved isOutdated comments(first:1){nodes{isCopilotCodeReview author{login}}}}}\
  }}\
}";

/// The first request's variables. `copilot` asks for the marks that decide the second request, and
/// is off for the red bar, which never reads threads, and with the Copilot rule off. `also` is the
/// override search (see `ALSO_HITS_CAP`), the red bar's alone. Either one off, the `@include` leaves
/// its fields out of the request, and GitHub charges nothing for them.
fn search_variables(query: &str, copilot: bool, also: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "q": query,
        "hits": SEARCH_HITS_CAP,
        "reviews": CHANGES_REVIEWS_CAP,
        "labels": LABELS_CAP,
        "copilot": copilot,
        // Declared non-null, so always sent; `withAlso` decides whether it is searched at all.
        "also": also.unwrap_or_default(),
        "withAlso": also.is_some(),
    })
}

/// The pull requests in a first answer whose threads are worth the second request: Copilot left a
/// review on it, and it has threads at all. A Copilot review that found nothing leaves no thread.
///
/// Copilot is recognised by `isCopilotCodeReview` or, failing that, by its login (`is_copilot`): the
/// field is new and undocumented, and the login is what this app matched on before it existed.
/// Anything unreadable here simply asks for no threads, which errs quiet like everything else.
fn copilot_thread_ids(body: &str) -> Vec<String> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let Some(nodes) = json.pointer("/data/search/nodes").and_then(|n| n.as_array()) else {
        return Vec::new();
    };
    nodes
        .iter()
        .filter(|node| node.pointer("/reviewThreads/totalCount").and_then(|c| c.as_u64()).unwrap_or(0) > 0)
        .filter(|node| {
            node.pointer("/copilotReviews/nodes").and_then(|n| n.as_array()).is_some_and(|reviews| {
                reviews.iter().any(|review| {
                    review.get("isCopilotCodeReview").and_then(|f| f.as_bool()) == Some(true)
                        || review.pointer("/author/login").and_then(|l| l.as_str()).is_some_and(is_copilot)
                })
            })
        })
        .filter_map(|node| node.get("id").and_then(|id| id.as_str()).map(str::to_string))
        .collect()
}

/// Puts the second answer's threads onto their pull requests in the first answer, so the bars judge
/// one body exactly as if a single request had carried every thread.
///
/// `Err` when the second answer is not a clean one: judging without the threads that were asked for
/// would quietly drop Copilot's open findings, so the caller fails the poll instead and the bars
/// hold what they last knew.
fn splice_threads(body: &str, threads_body: &str) -> Result<String, String> {
    let threads: serde_json::Value =
        serde_json::from_str(threads_body).map_err(|e| format!("unparseable review threads payload: {e}"))?;
    if let Some(errors) = threads.get("errors").and_then(|e| e.as_array()).filter(|e| !e.is_empty()) {
        let joined = errors.iter().filter_map(|e| e.get("message")?.as_str()).collect::<Vec<_>>().join("; ");
        return Err(format!("GraphQL reported an error reading review threads: {joined}"));
    }
    let by_id: std::collections::HashMap<&str, &serde_json::Value> = threads
        .pointer("/data/nodes")
        .and_then(|n| n.as_array())
        .ok_or("the review threads payload carried no pull requests")?
        .iter()
        .filter_map(|node| Some((node.get("id")?.as_str()?, node.get("reviewThreads")?)))
        .collect();

    let mut json: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("unparseable PR review payload: {e}"))?;
    if let Some(nodes) = json.pointer_mut("/data/search/nodes").and_then(|n| n.as_array_mut()) {
        for node in nodes {
            let id = node.get("id").and_then(|id| id.as_str()).map(str::to_string);
            if let Some(found) = id.as_deref().and_then(|id| by_id.get(id)) {
                node["reviewThreads"] = (*found).clone();
            }
        }
    }
    Ok(json.to_string())
}

/// How many pull requests the override search reads (`also` in `PR_REVIEWS_DOCUMENT`, where the
/// number is written out because a `const` cannot be spliced into a `&str`).
///
/// GitHub prices a request by the most it could return, rounded once for the whole request. The red
/// bar's own search is about 301 of those units, so ten more hits (about 31) still round to the same
/// 3 points: the override is free. Twenty would cost a point a minute. A label meant to be used now and
/// then never has more than ten pull requests waiting on you at once; past that, the extras are not
/// seen, which undercounts like every other cap here.
// Read only by the test that holds it to the `first:10` in the document.
#[cfg_attr(not(test), allow(dead_code))]
const ALSO_HITS_CAP: u32 = 10;

/// Moves the override search's hits (`data.also`) in with the red bar's own (`data.search`), each
/// pull request once, so every parser judges one list exactly as before.
///
/// A body with no override, or one that cannot be read, is returned untouched: the parsers then say
/// what they always said about it.
fn merge_also(body: &str) -> String {
    let Ok(mut json) = serde_json::from_str::<serde_json::Value>(body) else {
        return body.to_string();
    };
    let Some(also) = json.pointer_mut("/data/also").map(serde_json::Value::take) else {
        return body.to_string();
    };
    if let Some(data) = json.get_mut("data").and_then(|d| d.as_object_mut()) {
        data.remove("also");
    }
    let extra = also.get("nodes").and_then(|n| n.as_array()).cloned().unwrap_or_default();
    if let Some(nodes) = json.pointer_mut("/data/search/nodes").and_then(|n| n.as_array_mut()) {
        let id = |node: &serde_json::Value| node.get("id").and_then(|i| i.as_str()).map(str::to_string);
        let mut seen: std::collections::HashSet<String> = nodes.iter().filter_map(id).collect();
        for node in extra {
            // A hit without an id cannot be matched, so it is kept: undercounting is the worse error
            // for a pull request someone labelled precisely so it would be seen.
            let new = id(&node).is_none_or(|key| seen.insert(key));
            if new {
                nodes.push(node);
            }
        }
    }
    json.to_string()
}

/// [`classify_with`] for several bars judging one response.
fn classify_all(
    status: StatusCode,
    headers: &HeaderMap,
    body: &str,
    now: u64,
    parsers: &[BodyParser],
) -> Vec<PollResult> {
    parsers.iter().map(|parse| classify_with(status, headers, body, now, *parse)).collect()
}

/// GitHub's documented precedence for how long to wait after being limited.
///
/// Returns `None` when the response carries no rate-limit signal at all, which is how the
/// caller distinguishes "slow down" from an unrelated 403.
///
/// The body is read, not just the headers, because a **secondary** rate limit can arrive with
/// neither `retry-after` nor an exhausted primary quota — the quota headers still say there is
/// plenty left, and the only thing naming the limit is the JSON message. Read from headers alone
/// that response looks like a permission failure, which is a `Transient` — and three of those in
/// a row make every axis give up its last known count and blank the tray. Holding the count is
/// the whole point: a secondary limit says "you asked too fast", never "there is nothing there".
fn rate_limit_wait(headers: &HeaderMap, body: &str, now: u64) -> Option<Duration> {
    // 1. `retry-after` is an instruction, not a suggestion. Retrying inside this window is
    //    how a short secondary limit becomes a long one.
    if let Some(secs) = header_u64(headers, RETRY_AFTER.as_str()) {
        return Some(Duration::from_secs(secs));
    }

    // 2. Primary quota exhausted — wait for the reset timestamp.
    if header_u64(headers, "x-ratelimit-remaining") == Some(0) {
        let reset = header_u64(headers, "x-ratelimit-reset").unwrap_or(0);
        let wait = reset.saturating_sub(now);
        return Some(Duration::from_secs(wait.max(DEFAULT_RATE_LIMIT_WAIT.as_secs())));
    }

    // 3. A secondary limit that said so only in the body. Both wordings are matched: GitHub
    //    renamed "abuse detection mechanism" to "secondary rate limit" and still emits the old
    //    text from some endpoints. Lowercased first so a change of capitalisation cannot silently
    //    turn this back into a blanked tray.
    if is_secondary_rate_limit(body) {
        return Some(DEFAULT_RATE_LIMIT_WAIT);
    }

    None
}

/// Whether a 403/429 body is GitHub saying "too fast" rather than "not allowed".
fn is_secondary_rate_limit(body: &str) -> bool {
    let body = body.to_ascii_lowercase();
    body.contains("secondary rate limit") || body.contains("abuse detection mechanism")
}

fn describe(status: StatusCode, body: &str) -> String {
    format!("HTTP {status}: {}", truncate(body.trim(), MAX_DETAIL_CHARS))
}

use crate::log::truncate;

fn header_string(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get(name)?.to_str().ok().map(str::to_string)
}

fn header_u64(headers: &HeaderMap, name: &str) -> Option<u64> {
    header_string(headers, name)?.trim().parse().ok()
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {

    // ── Fates ──────────────────────────────────────────────────────────────

    fn pr(repo: &str, number: u64) -> PrRef {
        PrRef { host: "github.com".into(), repo: repo.into(), number }
    }

    /// Every value goes in as a variable, aliased per pull request, so a repository name can never
    /// change the query's shape.
    #[test]
    fn the_fates_request_asks_each_pull_request_through_variables() {
        let req = fates_request(&[pr("acme/web", 7), pr("acme/api", 12)]);
        let query = req["query"].as_str().unwrap();
        assert!(query.contains("p0: repository(owner: $o0, name: $n0)") && query.contains("pullRequest(number: $k0)"), "{query}");
        assert!(query.contains("p1: repository(owner: $o1, name: $n1)"), "{query}");
        assert!(query.contains("state") && query.contains("headRefOid"), "{query}");
        assert!(!query.contains("acme"), "names stay out of the query: {query}");
        assert_eq!(req["variables"], serde_json::json!({ "o0": "acme", "n0": "web", "k0": 7, "o1": "acme", "n1": "api", "k1": 12 }));
    }

    /// Merged carries the head it was merged at; closed and open say so; a lookup GitHub could not
    /// answer is unknown, and does not spoil the others.
    #[test]
    fn fates_are_read_per_pull_request() {
        let prs = [pr("acme/web", 7), pr("acme/web", 8), pr("acme/web", 9), pr("gone/repo", 1)];
        let body = r#"{"data":{
            "p0":{"pullRequest":{"state":"MERGED","headRefOid":"abc123"}},
            "p1":{"pullRequest":{"state":"CLOSED","headRefOid":"def"}},
            "p2":{"pullRequest":{"state":"OPEN","headRefOid":"fed"}},
            "p3":null},
          "errors":[{"type":"NOT_FOUND","path":["p3"],"message":"Could not resolve to a Repository"}]}"#;
        assert_eq!(
            parse_fates(body, &prs).unwrap(),
            vec![
                (prs[0].clone(), PrFate::Merged { head: "abc123".into() }),
                (prs[1].clone(), PrFate::Closed),
                (prs[2].clone(), PrFate::Open),
                (prs[3].clone(), PrFate::Unknown),
            ]
        );
    }

    /// No `data` at all is the request failing, not every pull request being unknown.
    #[test]
    fn a_fates_answer_without_data_is_an_error() {
        let body = r#"{"errors":[{"message":"Bad credentials"}]}"#;
        assert!(parse_fates(body, &[pr("acme/web", 7)]).is_err());
        assert!(parse_fates("not json", &[pr("acme/web", 7)]).is_err());
    }

    /// Merged without a head commit is not trusted as merged: the cleanup has nothing to compare with.
    #[test]
    fn merged_without_a_head_is_unknown() {
        let body = r#"{"data":{"p0":{"pullRequest":{"state":"MERGED"}}}}"#;
        assert_eq!(parse_fates(body, &[pr("acme/web", 7)]).unwrap(), vec![(pr("acme/web", 7), PrFate::Unknown)]);
    }

    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(
                reqwest::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
        }
        map
    }

    /// Shorthand: classify a REVIEW-REQUESTED (GraphQL) response.
    ///
    /// Named `search` historically, when this axis read REST Search. The name is kept because a dozen
    /// status-line and rate-limit tests below drive it, and none of them looks at the success body —
    /// so repointing it at the GraphQL parser preserves that coverage exactly rather than rewriting it.
    fn search(status: StatusCode, h: &HeaderMap, body: &str, now: u64) -> PollResult {
        classify_with(status, h, body, now, &|b| parse_reviewed(b, |_| true))
    }

    // ── Status-line and rate-limit handling ───────────────────────────────────

    /// Previously `.unwrap_or_default()` swallowed this into "nothing waiting".
    #[test]
    fn a_malformed_body_is_transient_not_clear() {
        assert!(matches!(
            search(StatusCode::OK, &headers(&[]), "not json at all", 0),
            PollResult::Transient(_)
        ));
    }

    // ── Changes-requested body parsing ────────────────────────────────────────

    /// Shorthand: classify a CHANGES-REQUESTED (GraphQL) response.
    fn changes(status: StatusCode, h: &HeaderMap, body: &str, now: u64) -> PollResult {
        classify_with(status, h, body, now, &|b| parse_reviewed(b, |pr| work_required(pr, Rules::ALL)))
    }

    /// One search hit, described by who blocked it and who has a re-review pending.
    ///
    /// `blockers` are logins whose latest opinionated review requested changes; `pending` are
    /// `(typename, login)` pairs for the pending review requests, so a `Team` can be expressed.
    fn hit(blockers: &[&str], pending: &[(&str, &str)]) -> String {
        let reviews = blockers
            .iter()
            .map(|l| format!(r#"{{"state":"CHANGES_REQUESTED","author":{{"login":"{l}"}}}}"#))
            .collect::<Vec<_>>()
            .join(",");
        let requests = pending
            .iter()
            .map(|(kind, login)| {
                let reviewer = if *kind == "Team" {
                    format!(r#"{{"__typename":"Team","name":"{login}"}}"#)
                } else {
                    format!(r#"{{"__typename":"User","login":"{login}"}}"#)
                };
                format!(r#"{{"requestedReviewer":{reviewer}}}"#)
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(
            r#"{{"latestOpinionatedReviews":{{"nodes":[{reviews}]}},"reviewRequests":{{"nodes":[{requests}]}}}}"#
        )
    }

    /// A hit that also carries its web URL, the way the real payload does.
    fn hit_at(url: &str, blockers: &[&str], pending: &[(&str, &str)]) -> String {
        let bare = hit(blockers, pending);
        format!(r#"{{"url":"{url}",{}"#, &bare[1..])
    }

    fn payload(hits: &[String]) -> String {
        format!(r#"{{"data":{{"search":{{"nodes":[{}]}}}}}}"#, hits.join(","))
    }

    fn count_of(body: &str) -> u32 {
        match changes(StatusCode::OK, &headers(&[]), body, 0) {
            PollResult::Fresh { count: Some(n), .. } => n,
            other => panic!("expected Fresh with a count, got {:?}", other),
        }
    }

    /// The bug this whole endpoint switch exists for: changes applied, review re-requested, and the
    /// bar stayed lit because `review:changes_requested` still matched.
    #[test]
    fn a_re_review_pending_from_the_blocker_is_not_on_you() {
        let body = payload(&[hit(&["alice"], &[("User", "alice")])]);
        match changes(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Fresh { present, count, .. } => {
                assert!(!present, "handed back to the reviewer, so nothing is on you");
                assert_eq!(count, Some(0));
            }
            other => panic!("expected Fresh, got {:?}", other),
        }
    }

    #[test]
    fn changes_requested_with_nothing_pending_is_still_on_you() {
        assert_eq!(count_of(&payload(&[hit(&["alice"], &[])])), 1);
    }

    /// Adding a fresh reviewer is not the same as addressing the blocker's objection.
    #[test]
    fn a_pending_request_for_someone_else_leaves_it_on_you() {
        assert_eq!(count_of(&payload(&[hit(&["alice"], &[("User", "bob")])])), 1);
    }

    /// A team has no login to intersect, so it cannot prove the blocker was asked again.
    #[test]
    fn a_pending_team_request_does_not_count_as_handing_it_back() {
        assert_eq!(count_of(&payload(&[hit(&["alice"], &[("Team", "backend")])])), 1);
    }

    /// Nobody's objection stands and nothing conflicts, so there is no work to report.
    ///
    /// This asserted the opposite until the axis grew its conflict half. The query was
    /// `review:changes_requested`, so GitHub had vouched that every hit carried an objection and an
    /// empty blocker list meant we could not see it. The query now asks for every open pull request
    /// of yours, so an empty blocker list is the ordinary case — most of your PRs — and counting it
    /// would light the bar permanently.
    #[test]
    fn a_hit_with_nothing_standing_against_it_is_not_work() {
        assert_eq!(count_of(&payload(&[hit(&[], &[("User", "alice")])])), 0);
        assert_eq!(count_of(&payload(&[r#"{}"#.to_string()])), 0, "a node with no fields at all");
    }

    #[test]
    fn several_blockers_need_all_of_them_asked_again() {
        let one_of_two = payload(&[hit(&["alice", "bob"], &[("User", "alice")])]);
        assert_eq!(
            count_of(&one_of_two),
            0,
            "any blocker asked again means the ball has moved, even if others also objected"
        );
    }

    #[test]
    fn a_mixed_page_counts_only_the_ones_still_on_you() {
        let body = payload(&[
            hit(&["alice"], &[("User", "alice")]), // handed back
            hit(&["bob"], &[]),                    // on you
            hit(&["carol"], &[("User", "dave")]),  // on you: wrong reviewer asked
            hit(&["erin"], &[("Team", "core")]),   // on you: team request proves nothing
        ]);
        assert_eq!(count_of(&body), 3);
    }

    /// The gotcha that makes this endpoint different from the other two: GraphQL reports failure with
    /// `200 OK` and an `errors` array. Reading only `data` would render a broken request as a
    /// confident zero — the one answer this module must never give.
    #[test]
    fn a_graphql_error_at_status_200_is_transient_not_zero() {
        let body = r#"{"data":null,"errors":[{"message":"Something went wrong"}]}"#;
        match changes(StatusCode::OK, &headers(&[]), body, 0) {
            PollResult::Transient(why) => assert!(why.contains("Something went wrong")),
            other => panic!("expected Transient, got {:?}", other),
        }
    }

    /// Partial success is still failure: an `errors` array alongside usable `data` means the page we
    /// were handed is incomplete, so counting it would undercount.
    #[test]
    fn errors_win_even_when_data_is_present() {
        let body = format!(
            r#"{{"data":{{"search":{{"nodes":[{}]}}}},"errors":[{{"message":"partial"}}]}}"#,
            hit(&["alice"], &[])
        );
        assert!(matches!(changes(StatusCode::OK, &headers(&[]), &body, 0), PollResult::Transient(_)));
    }

    #[test]
    fn a_response_with_neither_data_nor_errors_is_transient() {
        assert!(matches!(
            changes(StatusCode::OK, &headers(&[]), "{}", 0),
            PollResult::Transient(_)
        ));
    }

    #[test]
    fn malformed_changes_requested_body_is_transient() {
        assert!(matches!(
            changes(StatusCode::OK, &headers(&[]), "not json at all", 0),
            PollResult::Transient(_)
        ));
    }

    /// An empty page is a real answer, unlike every failure above.
    #[test]
    fn no_hits_means_nothing_is_on_you() {
        match changes(StatusCode::OK, &headers(&[]), &payload(&[]), 0) {
            PollResult::Fresh { present, count, .. } => {
                assert!(!present);
                assert_eq!(count, Some(0));
            }
            other => panic!("expected Fresh, got {:?}", other),
        }
    }

    /// The click target follows the count: only the still-on-you hits' URLs are handed out, in
    /// the order GitHub returned them, so the menu entry opens exactly what the dot claims.
    #[test]
    fn entries_are_collected_for_exactly_the_counted_hits() {
        let body = payload(&[
            hit_at("https://github.com/o/r/pull/1", &["alice"], &[("User", "alice")]), // handed back
            hit_at("https://github.com/o/r/pull/2", &["bob"], &[]),                    // on you
            hit_at("https://github.com/o/r/pull/3", &["carol"], &[("User", "dave")]),  // on you
        ]);
        match changes(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Fresh { count, prs, .. } => {
                assert_eq!(count, Some(2));
                let opened: Vec<String> =
                    prs.expect("a confirmed list").iter().map(|e| e.url.clone()).collect();
                assert_eq!(
                    opened,
                    vec![
                        "https://github.com/o/r/pull/2".to_string(),
                        "https://github.com/o/r/pull/3".to_string(),
                    ]
                );
            }
            other => panic!("expected Fresh, got {:?}", other),
        }
    }

    /// One counted hit without a URL poisons the whole list: opening two pages under a dot that
    /// says three would be the count and the click disagreeing — the fallback page is honest.
    #[test]
    fn a_counted_hit_without_a_url_yields_no_list_but_keeps_the_count() {
        let body = payload(&[
            hit_at("https://github.com/o/r/pull/2", &["bob"], &[]),
            hit(&["carol"], &[]), // counted, but the payload hole ate its URL
        ]);
        match changes(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Fresh { count, prs, .. } => {
                assert_eq!(count, Some(2));
                assert_eq!(prs, None);
            }
            other => panic!("expected Fresh, got {:?}", other),
        }
    }

    /// A confirmed-empty page is `Some(vec![])`, not `None` — the difference between "no PRs"
    /// and "could not read the list", which the menu fallback relies on.
    #[test]
    fn no_hits_yields_a_confirmed_empty_list() {
        match changes(StatusCode::OK, &headers(&[]), &payload(&[]), 0) {
            PollResult::Fresh { prs, .. } => assert_eq!(prs, Some(vec![])),
            other => panic!("expected Fresh, got {:?}", other),
        }
    }

    /// The document has to name every variable it uses, or GitHub rejects the whole query.
    #[test]
    fn the_query_document_declares_the_variables_it_sends() {
        for var in ["$q", "$hits", "$reviews", "$labels", "$copilot", "$also", "$withAlso"] {
            assert!(
                PR_REVIEWS_DOCUMENT.matches(var).count() >= 2,
                "{var} should be both declared and used"
            );
        }
    }

    // ── Approved body parsing ─────────────────────────────────────────────────

    /// One answer judged for two bars must say, for each, exactly what that bar's own request would
    /// have: sharing the request is a saving, never a change in what the bars show.
    #[test]
    fn one_body_judged_twice_matches_two_separate_answers() {
        let green: BodyParser = &|b| parse_reviewed(b, |pr| approved(pr, Rules::ALL));
        let amber: BodyParser = &|b| parse_reviewed(b, |pr| work_required(pr, Rules::ALL));
        let body = payload(&[
            reviewed("https://github.com/o/r/pull/1", &["APPROVED"]),
            reviewed("https://github.com/o/r/pull/2", &["CHANGES_REQUESTED"]),
        ]);
        for status in [StatusCode::OK, StatusCode::UNAUTHORIZED, StatusCode::BAD_GATEWAY] {
            let both = classify_all(status, &headers(&[]), &body, 0, &[green, amber]);
            assert_eq!(both.len(), 2, "{status}");
            assert_eq!(format!("{:?}", both[0]), format!("{:?}", classify_with(status, &headers(&[]), &body, 0, green)), "{status}");
            assert_eq!(format!("{:?}", both[1]), format!("{:?}", classify_with(status, &headers(&[]), &body, 0, amber)), "{status}");
        }
        let ok = classify_all(StatusCode::OK, &headers(&[]), &body, 0, &[green, amber]);
        assert!(matches!(ok[0], PollResult::Fresh { count: Some(1), .. }), "green: {:?}", ok[0]);
        assert!(matches!(ok[1], PollResult::Fresh { count: Some(1), .. }), "amber: {:?}", ok[1]);
    }

    /// Shorthand: classify an APPROVED (GraphQL) response.
    fn approved_resp(status: StatusCode, h: &HeaderMap, body: &str, now: u64) -> PollResult {
        classify_with(status, h, body, now, &|b| parse_reviewed(b, |pr| approved(pr, Rules::ALL)))
    }

    /// One search hit with the given latest opinionated review states, each from a distinct reviewer.
    fn reviewed(url: &str, states: &[&str]) -> String {
        let reviews = states
            .iter()
            .enumerate()
            .map(|(i, s)| format!(r#"{{"state":"{s}","author":{{"login":"r{i}"}}}}"#))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            r#"{{"url":"{url}","latestOpinionatedReviews":{{"nodes":[{reviews}]}},"reviewRequests":{{"nodes":[]}}}}"#
        )
    }

    /// The case that motivated the axis: a real approval in a repository where `reviewDecision` is
    /// `null`, so `review:approved` never matched it. Read off the reviews, it counts.
    #[test]
    fn an_approval_lights_the_bar_and_hands_out_its_entry() {
        let body = payload(&[reviewed("https://github.com/o/r/pull/2204", &["APPROVED"])]);
        match approved_resp(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Fresh { present, count, prs, .. } => {
                assert!(present);
                assert_eq!(count, Some(1));
                assert_eq!(
                    prs.map(|l| l[0].url.clone()),
                    Some("https://github.com/o/r/pull/2204".to_string())
                );
            }
            other => panic!("expected Fresh, got {:?}", other),
        }
    }

    /// One reviewer's yes does not outrank another's no. This is also what keeps the green and amber
    /// bars disjoint now that neither is filtered server-side.
    #[test]
    fn a_standing_objection_vetoes_an_approval() {
        let body = payload(&[
            reviewed("https://github.com/o/r/pull/1", &["APPROVED", "CHANGES_REQUESTED"]),
            reviewed("https://github.com/o/r/pull/2", &["CHANGES_REQUESTED", "APPROVED"]),
            reviewed("https://github.com/o/r/pull/3", &["APPROVED", "APPROVED"]),
        ]);
        match approved_resp(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Fresh { count, prs, .. } => {
                assert_eq!(count, Some(1), "only the unanimously approved PR counts");
                assert_eq!(
                    prs.map(|l| l[0].url.clone()),
                    Some("https://github.com/o/r/pull/3".to_string())
                );
            }
            other => panic!("expected Fresh, got {:?}", other),
        }
    }

    /// The server hands over *every* open PR, so this predicate is the only filter there is. Anything
    /// short of an `APPROVED` verdict — no reviews, a review list missing from the payload, or a state
    /// this parser does not know — must read as "not approved", the reverse of `still_on_you`'s lenience.
    #[test]
    fn without_an_approved_verdict_nothing_is_counted() {
        let body = payload(&[
            reviewed("https://github.com/o/r/pull/1", &[]),
            reviewed("https://github.com/o/r/pull/2", &["COMMENTED"]),
            reviewed("https://github.com/o/r/pull/3", &["DISMISSED"]),
            r#"{"url":"https://github.com/o/r/pull/4"}"#.to_string(),
        ]);
        match approved_resp(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Fresh { present, count, prs, .. } => {
                assert!(!present);
                assert_eq!(count, Some(0));
                assert_eq!(prs, Some(vec![]), "confirmed empty, not unreadable");
            }
            other => panic!("expected Fresh, got {:?}", other),
        }
    }

    /// A pull request in the merge queue is already on its way in: nothing left to tell you, so it is
    /// off the green bar. A hard rule rather than one of `Rules`, so even everything switched off keeps
    /// it. Absent reads as not queued, the same lenience `isDraft` gets.
    #[test]
    fn a_queued_approval_is_not_news() {
        let queued = format!(r#"{{"isInMergeQueue":true,{}"#, &reviewed("https://github.com/o/r/pull/1", &["APPROVED"])[1..]);
        let waiting = format!(r#"{{"isInMergeQueue":false,{}"#, &reviewed("https://github.com/o/r/pull/2", &["APPROVED"])[1..]);
        let unsaid = reviewed("https://github.com/o/r/pull/3", &["APPROVED"]);
        let body = payload(&[queued, waiting, unsaid]);
        for rules in [Rules::ALL, Rules::NONE] {
            let list = parse_reviewed(&body, |pr| approved(pr, rules)).expect("parses");
            assert_eq!(list.count, Some(2), "only the two outside the queue count");
            let urls: Vec<_> = list.prs.expect("a list").into_iter().map(|e| e.url).collect();
            assert_eq!(urls, ["https://github.com/o/r/pull/2", "https://github.com/o/r/pull/3"]);
        }
        assert!(PR_REVIEWS_DOCUMENT.contains(" isInMergeQueue "), "the document must ask for it");
    }

    /// Same error path as the changes-requested parser: a GraphQL-level failure must hold the last
    /// count rather than darken the bar.
    #[test]
    fn approved_graphql_errors_are_transient() {
        let body = r#"{"data":null,"errors":[{"message":"API rate limit exceeded"}]}"#;
        assert!(matches!(
            approved_resp(StatusCode::OK, &headers(&[]), body, 0),
            PollResult::Transient(_)
        ));
    }

    // ── Search body parsing ───────────────────────────────────────────────────

    #[test]
    fn no_hits_means_no_review_pending() {
        match search(StatusCode::OK, &headers(&[]), &payload(&[]), 0) {
            PollResult::Fresh { present, count, .. } => {
                assert!(!present);
                assert_eq!(count, Some(0));
            }
            other => panic!("expected Fresh, got {:?}", other),
        }
    }

    /// Every hit counts on this axis, and each one is named — which is the whole reason it left
    /// `total_count` behind: a number the page cannot expand into pull requests is not enough.
    #[test]
    fn every_hit_counts_for_review_requested_and_each_is_named() {
        let body = payload(&[
            hit_at("https://github.com/o/r/pull/1", &["alice"], &[("User", "alice")]),
            hit_at("https://github.com/o/r/pull/2", &[], &[]),
        ]);
        match search(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Fresh { present, count, prs, .. } => {
                assert!(present);
                assert_eq!(count, Some(2), "no client-side rule narrows this axis");
                let opened: Vec<String> =
                    prs.expect("a confirmed list").iter().map(|e| e.url.clone()).collect();
                assert_eq!(
                    opened,
                    vec![
                        "https://github.com/o/r/pull/1".to_string(),
                        "https://github.com/o/r/pull/2".to_string(),
                    ]
                );
            }
            other => panic!("expected Fresh, got {:?}", other),
        }
    }

    /// A body carrying neither `data` nor `errors` must not read as "nothing to review".
    #[test]
    fn a_body_with_neither_data_nor_errors_is_transient() {
        assert!(matches!(
            search(StatusCode::OK, &headers(&[]), r#"{"items":[]}"#, 0),
            PollResult::Transient(_)
        ));
    }

    #[test]
    fn malformed_search_body_is_transient() {
        assert!(matches!(
            search(StatusCode::OK, &headers(&[]), "<html>502</html>", 0),
            PollResult::Transient(_)
        ));
    }

    // ── Status handling, shared by both endpoints ─────────────────────────────

    #[test]
    fn unauthorized_is_distinct_from_transient() {
        assert!(matches!(search(StatusCode::UNAUTHORIZED, &headers(&[]), "{}", 0), PollResult::Unauthorized));
        assert!(matches!(search(StatusCode::UNAUTHORIZED, &headers(&[]), "{}", 0), PollResult::Unauthorized));
    }

    #[test]
    fn retry_after_takes_precedence() {
        let h = headers(&[("retry-after", "42"), ("x-ratelimit-remaining", "0")]);
        match search(StatusCode::FORBIDDEN, &h, "", 0) {
            PollResult::RateLimited { retry_after } => assert_eq!(retry_after, Duration::from_secs(42)),
            other => panic!("expected RateLimited, got {:?}", other),
        }
    }

    #[test]
    fn exhausted_quota_waits_for_reset() {
        let h = headers(&[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", "1000")]);
        match search(StatusCode::FORBIDDEN, &h, "", 100) {
            PollResult::RateLimited { retry_after } => assert_eq!(retry_after, Duration::from_secs(900)),
            other => panic!("expected RateLimited, got {:?}", other),
        }
    }

    /// A reset that has already elapsed must not produce a zero-second wait.
    #[test]
    fn stale_reset_falls_back_to_the_minimum() {
        let h = headers(&[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", "50")]);
        match search(StatusCode::FORBIDDEN, &h, "", 9_999) {
            PollResult::RateLimited { retry_after } => assert_eq!(retry_after, DEFAULT_RATE_LIMIT_WAIT),
            other => panic!("expected RateLimited, got {:?}", other),
        }
    }

    #[test]
    fn forbidden_without_rate_limit_signal_is_transient() {
        // e.g. the GitHub App lacks the Pull requests permission.
        assert!(matches!(
            search(StatusCode::FORBIDDEN, &headers(&[]), "missing permission", 0),
            PollResult::Transient(_)
        ));
    }

    /// The real 403 that blanked the tray: a secondary limit, no `retry-after`, and quota headers
    /// that still look healthy. Header-only classification called this a permission failure.
    #[test]
    fn secondary_rate_limit_in_the_body_is_rate_limited_not_transient() {
        let h = headers(&[("x-ratelimit-remaining", "4998")]);
        let body = r#"{"message":"You have exceeded a secondary rate limit. Please wait a few minutes before you try again.","documentation_url":"https://docs.github.com/rest/overview/rate-limits-for-the-rest-api"}"#;
        match search(StatusCode::FORBIDDEN, &h, body, 0) {
            PollResult::RateLimited { retry_after } => assert_eq!(retry_after, DEFAULT_RATE_LIMIT_WAIT),
            other => panic!("expected RateLimited, got {:?}", other),
        }
        assert!(matches!(
            search(StatusCode::FORBIDDEN, &h, body, 0),
            PollResult::RateLimited { .. }
        ));
    }

    /// GitHub's older wording for the same thing, still emitted by some endpoints.
    #[test]
    fn abuse_detection_wording_is_rate_limited() {
        let body = r#"{"message":"You have triggered an abuse detection mechanism."}"#;
        assert!(matches!(
            search(StatusCode::FORBIDDEN, &headers(&[]), body, 0),
            PollResult::RateLimited { .. }
        ));
    }

    /// An explicit `retry-after` still outranks the body's generic minute.
    #[test]
    fn retry_after_outranks_the_secondary_limit_default() {
        let h = headers(&[("retry-after", "120")]);
        match search(StatusCode::FORBIDDEN, &h, "secondary rate limit", 0) {
            PollResult::RateLimited { retry_after } => assert_eq!(retry_after, Duration::from_secs(120)),
            other => panic!("expected RateLimited, got {:?}", other),
        }
    }

    #[test]
    fn too_many_requests_is_rate_limited() {
        let h = headers(&[("retry-after", "7")]);
        assert!(matches!(
            search(StatusCode::TOO_MANY_REQUESTS, &h, "", 0),
            PollResult::RateLimited { .. }
        ));
    }

    #[test]
    fn server_error_is_transient() {
        assert!(matches!(
            search(StatusCode::INTERNAL_SERVER_ERROR, &headers(&[]), "boom", 0),
            PollResult::Transient(_)
        ));
    }

    #[test]
    fn truncate_respects_char_boundaries() {
        assert_eq!(truncate("\u{fc}n\u{ef}c\u{f6}d\u{e9}", 3), "\u{fc}n\u{ef}\u{2026}");
        assert_eq!(truncate("short", 50), "short");
    }

    // ── Copilot's unresolved comments ─────────────────────────────────────────

    /// A hit carrying review threads. `threads` are `(author, resolved, outdated)`.
    fn threaded(url: &str, threads: &[(&str, bool, bool)]) -> String {
        let nodes = threads
            .iter()
            .map(|(author, resolved, outdated)| {
                format!(
                    r#"{{"isResolved":{resolved},"isOutdated":{outdated},"comments":{{"nodes":[{{"author":{{"login":"{author}"}}}}]}}}}"#
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let bare = verdict_hit(url, &[], &[]);
        format!(r#"{{"reviewThreads":{{"nodes":[{nodes}]}},{}"#, &bare[1..])
    }

    const COPILOT: &str = "copilot-pull-request-reviewer";

    // ── The githoot label override ────────────────────────────────────────────

    fn red_hit(id: &str) -> String {
        format!(
            r#"{{"id":"{id}","url":"https://github.com/o/r/pull/{id}","latestOpinionatedReviews":{{"nodes":[]}},"reviewRequests":{{"nodes":[]}}}}"#
        )
    }

    fn red_count(body: &str) -> u32 {
        match classify_with(StatusCode::OK, &headers(&[]), body, 0, &|b| parse_reviewed(b, |_| true)) {
            PollResult::Fresh { count: Some(n), .. } => n,
            other => panic!("expected Fresh with a count, got {other:?}"),
        }
    }

    /// The override's hits join the red bar's own, so a labelled pull request from an ignored author
    /// is counted, listed and hooted like any other review request.
    #[test]
    fn override_hits_join_the_red_bars_own() {
        let body = format!(
            r#"{{"data":{{"search":{{"nodes":[{}]}},"also":{{"nodes":[{}]}}}}}}"#,
            red_hit("A"),
            red_hit("B")
        );
        assert_eq!(red_count(&merge_also(&body)), 2);
    }

    /// A pull request in both answers (labelled, and from someone nobody ignores) counts once.
    #[test]
    fn a_pull_request_found_by_both_searches_counts_once() {
        let body = format!(
            r#"{{"data":{{"search":{{"nodes":[{a}]}},"also":{{"nodes":[{a},{b}]}}}}}}"#,
            a = red_hit("A"),
            b = red_hit("B")
        );
        assert_eq!(red_count(&merge_also(&body)), 2);
    }

    /// No override asked for, or an answer without one: the body is judged exactly as before.
    #[test]
    fn a_body_without_an_override_is_left_alone() {
        let body = payload(&[red_hit("A")]);
        assert_eq!(merge_also(&body), body);
        assert_eq!(merge_also("not json"), "not json");
    }

    /// The override is asked for only when given, and costs nothing otherwise: `@include` leaves it out.
    #[test]
    fn the_override_search_is_requested_only_when_given() {
        let with = search_variables("q", false, Some("q label:githoot"));
        assert_eq!(with["withAlso"], true);
        assert_eq!(with["also"], "q label:githoot");
        let without = search_variables("q", false, None);
        assert_eq!(without["withAlso"], false);
        assert!(PR_REVIEWS_DOCUMENT.contains("also: search(query:$also"), "{PR_REVIEWS_DOCUMENT}");
        assert!(PR_REVIEWS_DOCUMENT.contains("@include(if:$withAlso)"));
        assert!(PR_REVIEWS_DOCUMENT.contains(&format!("first:{ALSO_HITS_CAP}")));
    }

    // ── Copilot's threads, in two steps ───────────────────────────────────────

    /// A first-step hit: no threads, only how many there are and who left a commenting review.
    /// `review` is `(isCopilotCodeReview, login)` of one such review, if any.
    fn marked(id: &str, threads: u32, review: Option<(Option<bool>, &str)>) -> String {
        let reviews = match review {
            Some((field, login)) => {
                let field = field.map_or(String::new(), |f| format!(r#""isCopilotCodeReview":{f},"#));
                format!(r#"{{{field}"author":{{"login":"{login}"}}}}"#)
            }
            None => String::new(),
        };
        format!(
            r#"{{"id":"{id}","url":"https://github.com/o/r/pull/{id}","latestOpinionatedReviews":{{"nodes":[]}},"reviewRequests":{{"nodes":[]}},"reviewThreads":{{"totalCount":{threads}}},"copilotReviews":{{"nodes":[{reviews}]}}}}"#
        )
    }

    /// Only a pull request Copilot reviewed *and* that has threads at all can have an open Copilot
    /// thread, so only those are worth the second, expensive request.
    #[test]
    fn threads_are_fetched_only_where_copilot_reviewed_and_left_threads() {
        let body = payload(&[
            marked("A", 2, Some((Some(true), COPILOT))),
            marked("B", 0, Some((Some(true), COPILOT))),
            marked("C", 3, Some((Some(false), "alice"))),
            marked("D", 3, None),
        ]);
        assert_eq!(copilot_thread_ids(&body), vec!["A".to_string()]);
    }

    /// The field is new and undocumented, so the login match stays as a fallback in both directions.
    #[test]
    fn copilot_is_recognised_by_its_field_or_by_its_login() {
        let body = payload(&[
            marked("A", 1, Some((None, "copilot-pull-request-reviewer[bot]"))),
            marked("B", 1, Some((Some(true), "Copilot"))),
        ]);
        assert_eq!(copilot_thread_ids(&body), vec!["A".to_string(), "B".to_string()]);
    }

    /// The second answer's threads land on their pull requests, and the bars then judge exactly what
    /// a single request carrying every thread would have shown.
    #[test]
    fn spliced_threads_judge_like_threads_fetched_in_one_request() {
        let body = payload(&[marked("A", 1, Some((Some(true), COPILOT))), marked("B", 0, None)]);
        let threads = format!(
            r#"{{"data":{{"nodes":[{{"id":"A","reviewThreads":{{"nodes":[{{"isResolved":false,"isOutdated":false,"comments":{{"nodes":[{{"isCopilotCodeReview":true,"author":{{"login":"{COPILOT}"}}}}]}}}}]}}}}]}}}}"#
        );
        let merged = splice_threads(&body, &threads).expect("a clean second answer must splice");
        assert_eq!(changes_count(&merged), 1, "A has an open Copilot thread, B nothing");
    }

    /// A first answer nobody needed threads for still parses: a thread count without threads is no work.
    #[test]
    fn a_thread_count_without_threads_is_no_work() {
        assert_eq!(changes_count(&payload(&[marked("A", 4, None)])), 0);
    }

    #[test]
    fn a_second_answer_with_errors_does_not_splice() {
        let body = payload(&[marked("A", 1, Some((Some(true), COPILOT)))]);
        assert!(splice_threads(&body, r#"{"data":null,"errors":[{"message":"boom"}]}"#).is_err());
        assert!(splice_threads(&body, "not json").is_err());
    }

    /// Copilot's own field marks a thread as its, whatever its login reads.
    #[test]
    fn a_thread_marked_as_copilots_counts_whatever_its_login() {
        let body = payload(&[
            r#"{"url":"https://github.com/o/r/pull/1","latestOpinionatedReviews":{"nodes":[]},"reviewRequests":{"nodes":[]},"reviewThreads":{"nodes":[{"isResolved":false,"isOutdated":false,"comments":{"nodes":[{"isCopilotCodeReview":true,"author":{"login":"Copilot"}}]}}]}}"#
                .to_string(),
        ]);
        assert_eq!(changes_count(&body), 1);
    }

    /// The marks are asked for only where they are used: never by the red bar, and not at all with
    /// the Copilot rule off. Off, the fields are left out of the request entirely and cost nothing.
    #[test]
    fn the_copilot_marks_are_requested_only_where_used() {
        assert_eq!(search_variables("q", true, None)["copilot"], true);
        assert_eq!(search_variables("q", false, None)["copilot"], false);
        assert!(search_variables("q", true, None).get("threads").is_none(), "threads are the second request's");
        assert!(PR_REVIEWS_DOCUMENT.contains("@include(if:$copilot)"));
        assert!(!PR_REVIEWS_DOCUMENT.contains("isResolved"), "no thread is read in the first request");
        assert!(PR_THREADS_DOCUMENT.contains("isCopilotCodeReview"));
    }

    /// Copilot reviews by *commenting* — it never approves and never requests changes — so
    /// `latestOpinionatedReviews` drops it entirely and `still_on_you` has never been able to see it.
    /// An unresolved thread is the only verdict it leaves.
    #[test]
    fn an_unresolved_copilot_thread_is_work() {
        let body = payload(&[threaded("https://github.com/o/r/pull/1", &[(COPILOT, false, false)])]);
        assert_eq!(changes_count(&body), 1);
    }

    #[test]
    fn a_resolved_copilot_thread_is_not_work() {
        let body = payload(&[threaded("https://github.com/o/r/pull/1", &[(COPILOT, true, false)])]);
        assert_eq!(changes_count(&body), 0);
    }

    /// A thread on a line you have since changed. GitHub's own UI hides these, and the code it
    /// pointed at is gone, so the bar does not keep burning for it.
    #[test]
    fn an_outdated_copilot_thread_is_not_work() {
        let body = payload(&[threaded("https://github.com/o/r/pull/1", &[(COPILOT, false, true)])]);
        assert_eq!(changes_count(&body), 0);
    }

    /// Humans get a verdict to express themselves with, and `still_on_you` already reads it. Counting
    /// every open human discussion thread as work would light the bar on ordinary conversation.
    #[test]
    fn an_unresolved_human_thread_is_not_work() {
        let body = payload(&[threaded("https://github.com/o/r/pull/1", &[("alice", false, false)])]);
        assert_eq!(changes_count(&body), 0);
    }

    /// REST spells the bot with a `[bot]` suffix and GraphQL is not documented to agree. Matching on
    /// the stem rather than picking one spelling makes the question moot.
    #[test]
    fn the_bot_login_matches_with_or_without_the_bot_suffix() {
        for spelling in [COPILOT, "copilot-pull-request-reviewer[bot]"] {
            let body = payload(&[threaded("https://github.com/o/r/pull/1", &[(spelling, false, false)])]);
            assert_eq!(changes_count(&body), 1, "{spelling}");
        }
    }

    /// Only the unresolved, current ones are counted, so the page can say how many.
    #[test]
    fn the_entry_carries_how_many_copilot_comments_are_open() {
        let body = payload(&[threaded(
            "https://github.com/o/r/pull/1",
            &[
                (COPILOT, false, false),
                (COPILOT, false, false),
                (COPILOT, true, false),
                (COPILOT, false, true),
                ("alice", false, false),
            ],
        )]);
        match changes(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Fresh { prs: Some(list), .. } => {
                assert_eq!(list[0].bot_review.as_ref().map(|b| b.unresolved), Some(2))
            }
            other => panic!("expected Fresh with a list, got {:?}", other),
        }
    }

    /// Same call as merge conflicts: work before news, and the two bars stay disjoint.
    #[test]
    fn unresolved_copilot_comments_veto_the_approved_count() {
        let approved_with_nits = format!(
            r#"{{"reviewThreads":{{"nodes":[{{"isResolved":false,"isOutdated":false,"comments":{{"nodes":[{{"author":{{"login":"{COPILOT}"}}}}]}}}}]}},{}"#,
            &verdict_hit("https://github.com/o/r/pull/1", &[("APPROVED", "alice")], &[])[1..]
        );
        match approved_resp(StatusCode::OK, &headers(&[]), &payload(&[approved_with_nits]), 0) {
            PollResult::Fresh { count, .. } => assert_eq!(count, Some(0)),
            other => panic!("expected Fresh, got {:?}", other),
        }
    }

    /// `copilotReviews=off` takes it back out of both rules, and the axes then stop asking for review
    /// threads at all, so the setting is a cost saving as well as a preference.
    #[test]
    fn the_setting_off_leaves_copilot_comments_out_of_both_bars() {
        let body = payload(&[threaded("https://github.com/o/r/pull/1", &[(COPILOT, false, false)])]);
        let off = classify_with(
            StatusCode::OK,
            &headers(&[]),
            &body,
            0,
            &|b| parse_reviewed(b, |pr| work_required(pr, Rules { bot_comments: false, ..Rules::ALL })),
        );
        match off {
            PollResult::Fresh { count, .. } => assert_eq!(count, Some(0), "not work when off"),
            other => panic!("expected Fresh, got {:?}", other),
        }

        let approved_with_nits = format!(
            r#"{{"reviewThreads":{{"nodes":[{{"isResolved":false,"isOutdated":false,"comments":{{"nodes":[{{"author":{{"login":"{COPILOT}"}}}}]}}}}]}},{}"#,
            &verdict_hit("https://github.com/o/r/pull/2", &[("APPROVED", "alice")], &[])[1..]
        );
        let still_approved = classify_with(
            StatusCode::OK,
            &headers(&[]),
            &payload(&[approved_with_nits]),
            0,
            &|b| parse_reviewed(b, |pr| approved(pr, Rules { bot_comments: false, ..Rules::ALL })),
        );
        match still_approved {
            PollResult::Fresh { count, .. } => assert_eq!(count, Some(1), "no veto when off"),
            other => panic!("expected Fresh, got {:?}", other),
        }
    }

    /// A hit with no `reviewThreads` at all — the axes that pass `first: 0` — must not read as work.
    #[test]
    fn a_hit_without_review_threads_is_not_work() {
        let body = payload(&[verdict_hit("https://github.com/o/r/pull/1", &[], &[])]);
        assert_eq!(changes_count(&body), 0);
    }

    /// Read through the review-requested parser, which keeps every hit — these tests are about what
    /// an entry *carries*, not about which predicate counts it.
    fn only_changes_entry(body: &str) -> PrEntry {
        match search(StatusCode::OK, &headers(&[]), body, 0) {
            PollResult::Fresh { prs: Some(list), .. } => {
                assert_eq!(list.len(), 1);
                list.into_iter().next().unwrap()
            }
            other => panic!("expected Fresh with a list, got {:?}", other),
        }
    }

    /// The node id is the ledger's key when GitHub sends one: unlike a URL it survives a repo rename,
    /// which would otherwise read as a brand-new pull request and hoot once for nothing.
    #[test]
    fn the_node_id_is_read_when_present() {
        let body = r#"{"id":"PR_kwDO","url":"https://github.com/o/r/pull/1","latestOpinionatedReviews":{"nodes":[]},"reviewRequests":{"nodes":[]}}"#.to_string();
        let e = only_changes_entry(&payload(&[body]));
        assert_eq!(e.id.as_deref(), Some("PR_kwDO"));
        assert_eq!(e.key(), "PR_kwDO");
    }

    /// And the URL stands in when it is not, so the ledger always has something to key on.
    #[test]
    fn the_url_is_the_key_when_there_is_no_node_id() {
        let e = only_changes_entry(&payload(&[verdict_hit("https://github.com/o/r/pull/1", &[], &[])]));
        assert_eq!(e.key(), "https://github.com/o/r/pull/1");
    }

    // ── Merge conflicts as work ───────────────────────────────────────────────

    /// A hit with an explicit `mergeable`, plus whoever is attached to it.
    ///
    /// `reviews` are `(state, login)` standing verdicts; `pending` are `(typename, name)` review
    /// requests. Both empty means nobody is looking at it.
    fn conflicted(
        url: &str,
        mergeable: &str,
        reviews: &[(&str, &str)],
        pending: &[(&str, &str)],
    ) -> String {
        let bare = verdict_hit(url, reviews, pending);
        format!(r#"{{"mergeable":"{mergeable}",{}"#, &bare[1..])
    }

    fn changes_count(body: &str) -> u32 {
        match changes(StatusCode::OK, &headers(&[]), body, 0) {
            PollResult::Fresh { count: Some(n), .. } => n,
            other => panic!("expected Fresh with a count, got {:?}", other),
        }
    }

    /// A conflict is work you owe someone, exactly as a changes-requested review is. The reviewer is
    /// waiting and cannot act until you rebase, which is the same situation the amber bar exists for.
    #[test]
    fn a_conflicting_pr_someone_is_waiting_on_counts_as_work() {
        let pending = conflicted("https://github.com/o/r/pull/1", "CONFLICTING", &[], &[("User", "alice")]);
        assert_eq!(changes_count(&payload(&[pending])), 1, "a reviewer is waiting on it");

        let reviewed = conflicted("https://github.com/o/r/pull/2", "CONFLICTING", &[("APPROVED", "bob")], &[]);
        assert_eq!(changes_count(&payload(&[reviewed])), 1, "a reviewer has spoken on it");
    }

    /// A conflict on a pull request nobody is attached to blocks nobody. It is yours to deal with when
    /// you get to it, and lighting the tray for it is the cry-wolf this bar has to avoid.
    #[test]
    fn a_conflicting_pr_nobody_is_reviewing_does_not_count() {
        let alone = conflicted("https://github.com/o/r/pull/1", "CONFLICTING", &[], &[]);
        assert_eq!(changes_count(&payload(&[alone])), 0);
    }

    /// The server-side query no longer filters at all, so a clean pull request with reviewers on it is
    /// the ordinary case and must stay dark.
    #[test]
    fn a_mergeable_pr_with_reviewers_is_not_work() {
        let clean = conflicted("https://github.com/o/r/pull/1", "MERGEABLE", &[("APPROVED", "bob")], &[]);
        assert_eq!(changes_count(&payload(&[clean])), 0);
    }

    /// `mergeable` is computed lazily: GitHub answers `UNKNOWN` until something asks, and asking is
    /// what starts the computation, so the *next* poll has the real answer. Counting `UNKNOWN` as a
    /// conflict would light the bar on every freshly pushed pull request and clear a minute later.
    /// Undercounting for one cycle beats a bar that blinks.
    #[test]
    fn an_uncomputed_mergeable_is_not_yet_a_conflict() {
        for absent in [
            conflicted("https://github.com/o/r/pull/1", "UNKNOWN", &[], &[("User", "alice")]),
            // The field missing outright, which is the same absence of evidence.
            verdict_hit("https://github.com/o/r/pull/2", &[], &[("User", "alice")]),
        ] {
            assert_eq!(changes_count(&payload(&[absent])), 0);
        }
    }

    /// Both halves of the bar, and a pull request that is in both is still one pull request.
    #[test]
    fn the_two_halves_are_counted_together_without_double_counting() {
        let body = payload(&[
            conflicted("https://github.com/o/r/pull/1", "CONFLICTING", &[("CHANGES_REQUESTED", "alice")], &[]),
            conflicted("https://github.com/o/r/pull/2", "MERGEABLE", &[("CHANGES_REQUESTED", "bob")], &[]),
            conflicted("https://github.com/o/r/pull/3", "CONFLICTING", &[("APPROVED", "carol")], &[]),
            conflicted("https://github.com/o/r/pull/4", "MERGEABLE", &[("APPROVED", "dave")], &[]),
        ]);
        assert_eq!(changes_count(&body), 3, "only the clean approved one is not work");
    }

    /// The green bar loses a conflicted pull request to the amber one, so the two never light for the
    /// same PR. A conflict is work before it is news.
    #[test]
    fn a_conflict_vetoes_the_approved_count() {
        let body = payload(&[conflicted(
            "https://github.com/o/r/pull/1",
            "CONFLICTING",
            &[("APPROVED", "alice")],
            &[],
        )]);
        match approved_resp(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Fresh { count, .. } => assert_eq!(count, Some(0)),
            other => panic!("expected Fresh, got {:?}", other),
        }
    }

    /// And the ordinary approval is untouched by the veto.
    #[test]
    fn a_clean_approval_still_counts() {
        let body = payload(&[conflicted(
            "https://github.com/o/r/pull/1",
            "MERGEABLE",
            &[("APPROVED", "alice")],
            &[],
        )]);
        match approved_resp(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Fresh { count, .. } => assert_eq!(count, Some(1)),
            other => panic!("expected Fresh, got {:?}", other),
        }
    }

    /// An approved pull request whose checks failed is work, not news: it leaves the green bar for
    /// the amber one. Only a definite failure or error moves it; pending, a missing rollup, or a state
    /// this version has never heard of leave the approval where it was.
    #[test]
    fn an_approved_pull_request_with_failed_checks_is_work_not_news() {
        let with_rollup = |state: &str| {
            let hit = reviewed("https://github.com/o/r/pull/1", &["APPROVED"]);
            format!(r#"{{"statusCheckRollup":{state},{}"#, &hit[1..])
        };
        for failed in [r#"{"state":"FAILURE"}"#, r#"{"state":"ERROR"}"#] {
            let body = payload(&[with_rollup(failed)]);
            assert_eq!(count_of(&body), 1, "{failed}: work required");
            match approved_resp(StatusCode::OK, &headers(&[]), &body, 0) {
                PollResult::Fresh { count, .. } => assert_eq!(count, Some(0), "{failed}: not on green"),
                other => panic!("expected Fresh, got {other:?}"),
            }
        }
        for fine in [r#"{"state":"SUCCESS"}"#, "null", r#"{"state":"EXPECTED"}"#, r#"{"state":"SOMETHING_NEW"}"#] {
            let body = payload(&[with_rollup(fine)]);
            assert_eq!(count_of(&body), 0, "{fine}: not work");
            match approved_resp(StatusCode::OK, &headers(&[]), &body, 0) {
                PollResult::Fresh { count, .. } => assert_eq!(count, Some(1), "{fine}: still approved"),
                other => panic!("expected Fresh, got {other:?}"),
            }
        }
    }

    /// Checks still running: not good news yet, and not work either. It shows on green once they pass.
    /// `EXPECTED` (a required check that never reported) does not hold it back, or it could wait forever.
    #[test]
    fn an_approved_pull_request_with_checks_still_running_waits_off_both_bars() {
        let hit = reviewed("https://github.com/o/r/pull/1", &["APPROVED"]);
        let body = payload(&[format!(r#"{{"statusCheckRollup":{{"state":"PENDING"}},{}"#, &hit[1..])]);
        assert_eq!(count_of(&body), 0, "not work");
        match approved_resp(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Fresh { count, .. } => assert_eq!(count, Some(0), "not green while running"),
            other => panic!("expected Fresh, got {other:?}"),
        }
    }

    /// Each rule on the green bar's line can be switched off, and off means ignored on both bars: a
    /// pull request is then neither held off green nor counted as work for that reason.
    #[test]
    fn a_rule_switched_off_is_ignored_on_both_bars() {
        let judge = |body: &str, rules: Rules| -> (u32, u32) {
            let count = |r: Result<Parsed, String>| r.expect("parses").count.expect("a count");
            (count(parse_reviewed(body, |pr| approved(pr, rules))), count(parse_reviewed(body, |pr| work_required(pr, rules))))
        };
        let with = |extra: &str| {
            let hit = conflicted("https://github.com/o/r/pull/1", "MERGEABLE", &[("APPROVED", "alice")], &[]);
            format!("{{{extra},{}", &hit[1..])
        };
        let conflict = payload(&[conflicted("https://github.com/o/r/pull/1", "CONFLICTING", &[("APPROVED", "alice")], &[])]);
        assert_eq!(judge(&conflict, Rules::ALL), (0, 1), "on: work");
        assert_eq!(judge(&conflict, Rules { conflicts: false, ..Rules::ALL }), (1, 0), "off: green, not work");

        let failed = payload(&[with(r#""statusCheckRollup":{"state":"FAILURE"}"#)]);
        assert_eq!(judge(&failed, Rules::ALL), (0, 1));
        assert_eq!(judge(&failed, Rules { failed_checks: false, ..Rules::ALL }), (1, 0));

        let running = payload(&[with(r#""statusCheckRollup":{"state":"PENDING"}"#)]);
        assert_eq!(judge(&running, Rules::ALL), (0, 0), "on: waits");
        assert_eq!(judge(&running, Rules { running_checks: false, ..Rules::ALL }), (1, 0), "off: green at once");
    }

    /// Red CI is work as soon as someone is waiting on the pull request, approved or not: a reviewer
    /// requested and nothing reviewed yet is the case that was missed. With nobody attached it blocks
    /// nobody and stays quiet, the same line a conflict draws.
    #[test]
    fn failed_checks_with_someone_waiting_are_work() {
        let red = |hit: String| format!(r#"{{"statusCheckRollup":{{"state":"FAILURE"}},{}"#, &hit[1..]);
        let requested = conflicted("https://github.com/o/r/pull/1", "MERGEABLE", &[], &[("User", "alice")]);
        assert_eq!(count_of(&payload(&[red(requested)])), 1, "a requested reviewer waits on red CI");
        let nobody = reviewed("https://github.com/o/r/pull/1", &[]);
        assert_eq!(count_of(&payload(&[red(nobody)])), 0, "nobody attached, nobody blocked");
    }

    /// The reviewer rule is amber's own and narrows conflicts as it narrows failed checks: off, a
    /// conflict counts with nobody attached too.
    #[test]
    fn a_conflict_counts_with_nobody_attached_when_the_reviewer_rule_is_off() {
        let body = payload(&[conflicted("https://github.com/o/r/pull/1", "CONFLICTING", &[], &[])]);
        let count = |rules: Rules| parse_reviewed(&body, |pr| work_required(pr, rules)).expect("parses").count.expect("a count");
        assert_eq!(count(Rules::ALL), 0, "nobody attached, nobody blocked");
        assert_eq!(count(Rules { amber_need_reviewer: false, ..Rules::ALL }), 1);
        assert_eq!(count(Rules { amber_need_reviewer: false, conflicts: false, ..Rules::ALL }), 0);
    }

    /// The reviewer filter switched off: red CI counts with nobody attached too. Switched-off failed
    /// checks still count nothing, whatever the filter says.
    #[test]
    fn failed_checks_count_with_nobody_attached_when_the_reviewer_filter_is_off() {
        let nobody = reviewed("https://github.com/o/r/pull/1", &[]);
        let body = payload(&[format!(r#"{{"statusCheckRollup":{{"state":"FAILURE"}},{}"#, &nobody[1..])]);
        let count = |rules: Rules| parse_reviewed(&body, |pr| work_required(pr, rules)).expect("parses").count.expect("a count");
        assert_eq!(count(Rules::ALL), 0);
        assert_eq!(count(Rules { amber_need_reviewer: false, ..Rules::ALL }), 1);
        assert_eq!(count(Rules { amber_need_reviewer: false, failed_checks: false, ..Rules::ALL }), 0);
    }

    /// The conflict reaches the page too, or a pull request counted for a reason the page cannot show
    /// is a number with no explanation behind it.
    #[test]
    fn a_conflict_is_carried_on_the_entry() {
        let body = payload(&[conflicted(
            "https://github.com/o/r/pull/1",
            "CONFLICTING",
            &[("APPROVED", "alice")],
            &[],
        )]);
        match changes(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Fresh { prs: Some(list), .. } => assert!(list[0].conflicting),
            other => panic!("expected Fresh with a list, got {:?}", other),
        }
    }

    // ── Rich entries ──────────────────────────────────────────────────────────

    /// A hit carrying every display field the page shows, as the real payload sends it.
    fn rich_hit(url: &str, number: u64, title: &str, repo: &str, author: &str, rollup: &str) -> String {
        let fields = [
            format!(r#""url":"{url}""#),
            format!(r#""title":"{title}""#),
            format!(r#""number":{number}"#),
            r#""isDraft":false"#.to_string(),
            r#""updatedAt":"2026-09-15T09:12:33Z""#.to_string(),
            format!(r#""repository":{{"nameWithOwner":"{repo}"}}"#),
            format!(r#""author":{{"login":"{author}"}}"#),
            r#""headRefName":"fix-debounce""#.to_string(),
            r#""labels":{"nodes":[{"name":"bug"},{"name":"backend"}]}"#.to_string(),
            r#""additions":120,"deletions":30,"changedFiles":4"#.to_string(),
            format!(r#""statusCheckRollup":{rollup}"#),
            r#""latestOpinionatedReviews":{"nodes":[{"state":"APPROVED","author":{"login":"alice"}}]}"#
                .to_string(),
            r#""reviewRequests":{"nodes":[]}"#.to_string(),
        ];
        format!("{{{}}}", fields.join(","))
    }

    /// A hit built from an explicit review list and pending-request list, for the verdict tests.
    fn verdict_hit(url: &str, reviews: &[(&str, &str)], pending: &[(&str, &str)]) -> String {
        let reviews = reviews
            .iter()
            .map(|(state, login)| format!(r#"{{"state":"{state}","author":{{"login":"{login}"}}}}"#))
            .collect::<Vec<_>>()
            .join(",");
        let requests = pending
            .iter()
            .map(|(kind, name)| {
                let key = if *kind == "Team" { "slug" } else { "login" };
                format!(r#"{{"requestedReviewer":{{"__typename":"{kind}","{key}":"{name}"}}}}"#)
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(
            r#"{{"url":"{url}","latestOpinionatedReviews":{{"nodes":[{reviews}]}},"reviewRequests":{{"nodes":[{requests}]}}}}"#
        )
    }

    /// A partial answer: real `data` alongside a per-node `errors` entry, which is exactly what
    /// GitHub sends when one field of one hit is refused.
    fn with_errors(hits: &[String], error: &str) -> String {
        format!(
            r#"{{"data":{{"search":{{"nodes":[{}]}}}},"errors":[{error}]}}"#,
            hits.join(",")
        )
    }

    fn only_entry(body: &str) -> PrEntry {
        match approved_resp(StatusCode::OK, &headers(&[]), body, 0) {
            PollResult::Fresh { prs: Some(list), .. } => {
                assert_eq!(list.len(), 1, "expected exactly one entry");
                list.into_iter().next().unwrap()
            }
            other => panic!("expected Fresh with a list, got {:?}", other),
        }
    }

    /// Every display field survives the trip from payload to `PrEntry`. This is the whole point of
    /// the change: the poll used to read these and throw them away.
    #[test]
    fn a_rich_hit_is_read_in_full() {
        let body = payload(&[rich_hit(
            "https://github.com/o/r/pull/7",
            7,
            "Fix the debounce",
            "o/r",
            "octocat",
            r#"{"state":"SUCCESS"}"#,
        )]);
        let e = only_entry(&body);
        assert_eq!(e.url, "https://github.com/o/r/pull/7");
        assert_eq!(e.title.as_deref(), Some("Fix the debounce"));
        assert_eq!(e.number, Some(7));
        assert_eq!(e.repo.as_deref(), Some("o/r"));
        assert_eq!(e.author.as_deref(), Some("octocat"));
        assert_eq!(e.updated_at.as_deref(), Some("2026-09-15T09:12:33Z"));
        assert!(!e.is_draft);
        assert_eq!(e.checks, CheckRollup::Success);
        assert_eq!(e.verdicts, vec![Verdict { login: "alice".into(), state: ReviewState::Approved }]);
        assert!(e.pending.is_empty());
        // What Agents needs to check the pull request out, without asking GitHub again:
        // its branch by name, and the ref GitHub publishes on the base repository for every pull
        // request, forks included.
        assert_eq!(e.branch.as_deref(), Some("fix-debounce"));
        assert_eq!(e.head_ref.as_deref(), Some("refs/pull/7/head"));
        assert_eq!(e.labels, ["bug", "backend"], "labels, in GitHub's order");
        assert_eq!(e.changes, Some(Changes { additions: 120, deletions: 30, files: 4 }));
    }

    /// No number, no ref: the ref is built from it, and a guess would fetch someone else's work.
    #[test]
    fn a_hit_without_a_number_has_no_head_ref() {
        let body = payload(&[r#"{"url":"https://github.com/o/r/pull/7"}"#.to_string()]);
        let Ok(parsed) = parse_reviewed(&body, |_| true) else { panic!("parses") };
        let e = &parsed.prs.expect("a list")[0];
        assert_eq!(e.head_ref, None);
        assert_eq!(e.branch, None);
    }

    /// A repository with no checks configured answers `null`, and that is not a failure. Painting it
    /// red would invent a problem; grey says what is actually known.
    #[test]
    fn a_null_status_rollup_reads_as_unknown_not_failing() {
        let body = payload(&[rich_hit("https://github.com/o/r/pull/1", 1, "t", "o/r", "a", "null")]);
        assert_eq!(only_entry(&body).checks, CheckRollup::Unknown);
    }

    /// Every display field is lenient: a hole degrades the entry, never the count. Only `url` is
    /// load-bearing, and that rule is asserted separately.
    #[test]
    fn a_hit_missing_its_display_fields_still_lists() {
        let body =
            payload(&[verdict_hit("https://github.com/o/r/pull/1", &[("APPROVED", "a")], &[])]);
        let e = only_entry(&body);
        assert_eq!(e.title, None);
        assert_eq!(e.number, None);
        assert_eq!(e.repo, None);
        assert_eq!(e.author, None);
        assert_eq!(e.checks, CheckRollup::Unknown);
        assert!(!e.is_draft, "a missing isDraft is not a draft");
    }

    /// The page names who said what, so "2 reviewers" never has to stand in for "bob objected".
    #[test]
    fn review_verdicts_name_who_said_what() {
        let body = payload(&[verdict_hit(
            "https://github.com/o/r/pull/1",
            &[("APPROVED", "alice"), ("CHANGES_REQUESTED", "bob")],
            &[("User", "carol")],
        )]);
        match changes(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Fresh { prs: Some(list), .. } => {
                let e = &list[0];
                assert_eq!(
                    e.verdicts,
                    vec![
                        Verdict { login: "alice".into(), state: ReviewState::Approved },
                        Verdict { login: "bob".into(), state: ReviewState::ChangesRequested },
                    ]
                );
                assert_eq!(e.pending, vec![Reviewer::User("carol".into())]);
            }
            other => panic!("expected Fresh with a list, got {:?}", other),
        }
    }

    /// A team has no login, which is why `still_on_you` cannot match it. The page can still name it,
    /// so "waiting on someone" beats a silently empty row.
    #[test]
    fn a_team_reviewer_is_named_by_slug() {
        let body = payload(&[verdict_hit(
            "https://github.com/o/r/pull/1",
            &[("CHANGES_REQUESTED", "bob")],
            &[("Team", "backend")],
        )]);
        match changes(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Fresh { prs: Some(list), .. } => {
                assert_eq!(list[0].pending, vec![Reviewer::Team("backend".into())]);
            }
            other => panic!("expected Fresh with a list, got {:?}", other),
        }
    }

    // ── Degradable errors ─────────────────────────────────────────────────────

    /// A token that cannot read the check rollup must cost that one field, not the whole poll.
    ///
    /// Under the old all-errors-are-fatal rule this answer became `Transient` on every cycle, and the
    /// bar froze at its last count forever. That is the failure that killed the merge-ready axis from
    /// 1.7.0 to 1.10.0, and the rollup is display-only now, so there is nothing to protect by failing.
    #[test]
    fn a_forbidden_on_status_check_rollup_degrades_the_field_and_keeps_the_count() {
        let body = with_errors(
            &[rich_hit("https://github.com/o/r/pull/1", 1, "t", "o/r", "a", "null")],
            r#"{"type":"FORBIDDEN","path":["search","nodes",0,"statusCheckRollup"],"message":"Resource not accessible by integration"}"#,
        );
        match approved_resp(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Fresh { count, prs, .. } => {
                assert_eq!(count, Some(1), "the hit still counts");
                assert_eq!(prs.expect("still a confirmed list")[0].checks, CheckRollup::Unknown);
            }
            other => panic!("expected Fresh, got {:?}", other),
        }
    }

    /// A refusal at the page level is the whole answer being denied. There is nothing to salvage, and
    /// reporting a confident zero is the one thing this module refuses to do.
    #[test]
    fn a_forbidden_at_the_search_root_is_still_fatal() {
        let body = r#"{"data":null,"errors":[{"type":"FORBIDDEN","path":["search"],"message":"nope"}]}"#;
        assert!(matches!(
            approved_resp(StatusCode::OK, &headers(&[]), body, 0),
            PollResult::Transient(_)
        ));
    }

    /// A team asked to review cannot be read without the org's "Members: read", which the GitHub App
    /// does not have. On QUMEA/cloud-iac-hub#825 (team `cloud-admins`) that refusal froze the amber and
    /// green bars for as long as the request stood. It costs the team its place among the pending
    /// reviewers, not the poll, in the main search and the `also` one alike.
    #[test]
    fn a_team_reviewer_the_app_cannot_read_degrades_to_no_reviewer() {
        for root in ["search", "also"] {
            let body = with_errors(
                &[rich_hit("https://github.com/o/r/pull/1", 1, "t", "o/r", "a", "null")],
                &format!(
                    r#"{{"type":"FORBIDDEN","path":["{root}","nodes",0,"reviewRequests","nodes",0,"requestedReviewer"],"message":"Resource not accessible by integration"}}"#
                ),
            );
            match approved_resp(StatusCode::OK, &headers(&[]), &body, 0) {
                PollResult::Fresh { count, .. } => assert_eq!(count, Some(1), "{root}: the hit still counts"),
                other => panic!("{root}: expected Fresh, got {other:?}"),
            }
        }
    }

    /// A fatal error says where it struck, so the log names the field GitHub refused and not only
    /// GitHub's generic "Resource not accessible by integration".
    #[test]
    fn a_fatal_error_names_its_path() {
        let body = with_errors(
            &[rich_hit("https://github.com/o/r/pull/1", 1, "t", "o/r", "a", "null")],
            r#"{"type":"FORBIDDEN","path":["search","nodes",0,"latestOpinionatedReviews"],"message":"nope"}"#,
        );
        match approved_resp(StatusCode::OK, &headers(&[]), &body, 0) {
            PollResult::Transient(why) => {
                assert!(why.contains("nope at search.nodes.0.latestOpinionatedReviews"), "{why}")
            }
            other => panic!("expected Transient, got {other:?}"),
        }
    }

    /// An error naming a field nobody allowed to degrade stays fatal, so the tolerance cannot quietly
    /// grow to cover a field the count depends on.
    #[test]
    fn a_forbidden_on_a_field_outside_the_allowlist_is_still_fatal() {
        let body = with_errors(
            &[rich_hit("https://github.com/o/r/pull/1", 1, "t", "o/r", "a", "null")],
            r#"{"type":"FORBIDDEN","path":["search","nodes",0,"latestOpinionatedReviews"],"message":"nope"}"#,
        );
        assert!(matches!(
            approved_resp(StatusCode::OK, &headers(&[]), &body, 0),
            PollResult::Transient(_)
        ));
    }

    /// An error with no path at all cannot be attributed to one hit, so it is the query breaking.
    #[test]
    fn an_error_without_a_path_is_still_fatal() {
        let body = r#"{"data":null,"errors":[{"message":"Parse error on \"foo\""}]}"#;
        assert!(matches!(
            approved_resp(StatusCode::OK, &headers(&[]), body, 0),
            PollResult::Transient(_)
        ));
    }

    // ── The document ──────────────────────────────────────────────────────────

    /// The documents have to fetch every field `entry_from` reads, or the page silently renders a row
    /// of unknowns and nothing fails loudly enough to notice. The threads come from the second one.
    #[test]
    fn the_query_document_fetches_every_field_the_entry_reads() {
        for field in [
            "id",
            "url",
            "title",
            "number",
            "isDraft",
            "updatedAt",
            "nameWithOwner",
            "statusCheckRollup",
            "mergeable",
            "rateLimit",
            "headRefName",
            "labels",
            "additions",
            "deletions",
            "changedFiles",
        ] {
            assert!(PR_REVIEWS_DOCUMENT.contains(field), "document is missing {field}");
        }
        for field in ["id", "reviewThreads", "isResolved", "isOutdated", "isCopilotCodeReview", "rateLimit"] {
            assert!(PR_THREADS_DOCUMENT.contains(field), "threads document is missing {field}");
        }
    }

    /// Resolving a `PullRequestCommit` needs the App's **Contents: read**, which it deliberately does
    /// not request. That detour left the merge-ready axis dead from 1.7.0 to 1.10.0, failing every poll
    /// with `{"type":"FORBIDDEN","path":["search","nodes",0,"commits","nodes",0]}`.
    /// `PullRequest.statusCheckRollup` is the same head-commit rollup at no permission cost. Never go
    /// back.
    #[test]
    fn the_document_never_walks_through_commits() {
        assert!(
            !PR_REVIEWS_DOCUMENT.contains("commits"),
            "a PullRequestCommit needs Contents: read; ask the PullRequest for its rollup instead"
        );
    }

}
