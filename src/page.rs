//! The HTML for GitHoot's own pull-request pages.
//!
//! Pure functions only: every one of them takes what it needs and returns a `String`, so the whole
//! page is assertable without a socket, a browser or a clock. `serve` is the I/O half and holds no
//! rendering; this module holds no I/O. That split is what lets the security-critical parts — the
//! escaping and the URL guard — be tested directly rather than inferred from a screenshot.
//!
//! The page exists because GitHub's own search pages cannot express what two of the three bars count,
//! and because opening one browser tab per pull request was the alternative.

use crate::portal::types::{Changes, CheckRollup, PrEntry, ReviewState, Reviewer};
use crate::portal::PortalInfo;

/// What a PR page needs to offer mute links: where to post them, and which pull requests are muted
/// right now and until when. `None` wherever a page is rendered without them (most tests), which
/// renders exactly what the page rendered before mutes existed.
#[derive(Clone, Copy)]
pub struct Mutes<'a> {
    pub token: &'a str,
    pub axis: PrAxis,
    pub now_unix: u64,
    pub until: &'a dyn Fn(&str) -> Option<u64>,
}

impl Mutes<'_> {
    fn of(&self, e: &PrEntry) -> Option<u64> {
        (self.until)(e.key())
    }
}

/// One portal's share of an axis page: who it is, and what it last confirmed.
///
/// `entries` carries the distinction the whole page is built around: `None` is "no confirmed list" —
/// the axis is off, has never answered, or the track gave up — and `Some(&[])` is a confirmed empty.
/// Rendering the first as "0 pull requests" would assert something GitHoot does not know, which is
/// the one thing this codebase refuses to do.
///
/// With one group the page renders exactly as it did before portals existed: no heading, the
/// group's own inbox in the empty states and the footer. With several, each group gets a heading
/// and its own empty state, because "nothing here" on GitLab says nothing about GitHub.
pub struct PortalGroup<'a> {
    pub info: &'a PortalInfo,
    pub entries: Option<&'a [PrEntry]>,
}

/// The groups for one axis, from what the poll loop last published.
pub fn groups(from: &[(PortalInfo, Option<Vec<PrEntry>>)]) -> Vec<PortalGroup<'_>> {
    from.iter().map(|(info, entries)| PortalGroup { info, entries: entries.as_deref() }).collect()
}
use crate::icons;
use crate::state::PrAxis;
use std::time::Duration;

/// Escapes text for HTML, in both element content and double-quoted attribute values.
///
/// `&` first, or an already-escaped `&lt;` would come back as `&amp;amp;lt;`. `'` is escaped as
/// `&#39;` rather than `&apos;`, which is not an HTML4 entity. Every attribute this page writes is
/// double-quoted, so escaping `"` is what matters there; `'` is escaped anyway, so a later change of
/// quoting style cannot silently open a hole.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// The URL as an `href`, or `None` when it must not become a link.
///
/// **`esc` is not enough for an `href`.** `javascript:alert(1)` contains not one escapable character
/// and would survive untouched into a link the page invites the user to click. So this is an
/// allowlist of exactly one prefix, not a denylist of schemes: `url` comes from the portal's own
/// `url` field on a pull request, which on GitHub is always `https://github.com/owner/repo/pull/N`,
/// and anything else is either a payload the portal could not have sent or one we should not be
/// following. The caller renders a rejected URL as escaped text, so nothing is hidden — it just is
/// not clickable.
///
/// `prefix` is the portal's `PortalInfo::link_prefix`, so a GitLab pull request under the GitLab
/// group is a link and the same URL under the GitHub group is text. The trailing slash in the prefix
/// is load-bearing: without it `https://github.com.evil.com/` passes.
pub fn safe_url<'a>(url: &'a str, prefix: &str) -> Option<&'a str> {
    url.starts_with(prefix).then_some(url)
}

/// GitHub's `updatedAt` as a short relative age.
///
/// Parsed by hand from the fixed-width `YYYY-MM-DDTHH:MM:SSZ` GitHub always sends. A date crate for
/// one subtitle would be a new dependency in a crate where every one is argued for, and `log.rs`
/// already does the same arithmetic in the other direction for its timestamps.
///
/// Anything unparseable falls back to the raw text: honest about what GitHub said, and it cannot
/// panic. A timestamp in the future — a local clock a few seconds behind GitHub's — reads "just now"
/// rather than a negative age.
pub fn age(iso: &str, now_unix: u64) -> String {
    let Some(then) = unix_from_iso(iso) else { return iso.to_string() };
    let elapsed = now_unix.saturating_sub(then);
    match elapsed {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{} m", elapsed / 60),
        3600..=86_399 => format!("{} h", elapsed / 3600),
        _ => format!("{} d", elapsed / 86_400),
    }
}

/// `YYYY-MM-DDTHH:MM:SSZ` to a unix timestamp, or `None` if it is not that shape.
fn unix_from_iso(iso: &str) -> Option<u64> {
    let b = iso.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':'
    {
        return None;
    }
    let num = |r: std::ops::Range<usize>| iso.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    // Howard Hinnant's days-from-civil: exact for every proleptic Gregorian date, no tables, no
    // leap-year special cases beyond the ones already folded into the arithmetic.
    let y = if mo <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + mi * 60 + sec).ok()
}

/// The accent for `axis`, taken from the tray icon rather than written out again here.
fn accent(axis: PrAxis) -> String {
    icons::css_hex(match axis {
        PrAxis::ReviewRequested => icons::REVIEW_DOT_COLOR,
        PrAxis::ReadyToMerge => icons::MERGE_DOT_COLOR,
        PrAxis::ChangesRequested => icons::CHANGES_DOT_COLOR,
    })
}

/// The page's own heading for `axis` — what the bar means, not what the menu entry does.
pub(crate) fn heading(axis: PrAxis) -> &'static str {
    match axis {
        PrAxis::ReviewRequested => "Awaiting your review",
        PrAxis::ReadyToMerge => "Approved",
        PrAxis::ChangesRequested => "Work required",
    }
}

/// The checks pill: a CSS class and the words beside it.
///
/// `Unknown` is deliberately neutral. GitHub answers `null` for a repository with no checks at all,
/// and a refused field degrades to the same value, so red here would be a claim neither case supports.
fn checks_pill(checks: CheckRollup) -> (&'static str, &'static str) {
    match checks {
        CheckRollup::Success => ("checks-success", "Checks passing"),
        CheckRollup::Pending => ("checks-pending", "Checks running"),
        CheckRollup::Failure => ("checks-failure", "Checks failing"),
        CheckRollup::Error => ("checks-failure", "Checks errored"),
        CheckRollup::Expected => ("checks-pending", "Checks expected"),
        CheckRollup::Unknown => ("checks-unknown", "Checks unknown"),
    }
}

/// Everything the page needs that never changes: one `&'static str`, zero interpolation.
///
/// The accent is the only colour that varies, and it arrives as a `--accent` custom property that
/// `axis_page` appends **after** this sheet. This sheet therefore does not define `--accent` at all:
/// it did once, as a grey default written before the axis colour, and later-wins meant every page
/// rendered grey while the test that checked for the right hex still passed, because the hex was
/// present — just overridden. One definition, and it is the axis's.
///
/// Keeping the sheet itself constant is what makes `style-src 'unsafe-inline'` safe in the CSP:
/// nothing user-controlled can reach it.
///
/// **The accent is ornament, never text.** `#1AC94A` on white is about 2:1 contrast, unreadable as
/// prose. It is used for borders, dots and filled badges with white text — never for a text colour on
/// the page background.
pub(crate) const STYLESHEET: &str = "\
:root{--bg:#f7f7f5;--card:#fff;--ink:#17181a;--dim:#5e6066;--line:#e2e2de;--line-2:#cfcfca;\
--sunk:#f0f0ed;--ok:#1A7F3C;--warn:#8a5a00;--bad:#b02525;--on-ink:#fff;--mark:#1f1f1f;\
--c-merge:#1AC94A;--c-review:#F03E3E;--c-changes:#E08A00;--shadow:rgba(0,0,0,.14);--r:6px;\
--sans:system-ui,-apple-system,Segoe UI Variable Text,Segoe UI,Roboto,sans-serif;\
--mono:ui-monospace,SFMono-Regular,Cascadia Mono,Menlo,Consolas,monospace}\
@media(prefers-color-scheme:dark){:root{--bg:#121314;--card:#18191b;--ink:#ececea;--dim:#9b9da2;\
--line:#2a2b2e;--line-2:#3a3b3f;--sunk:#1e1f22;--ok:#4ad07a;--warn:#e0a44a;--bad:#f07070;--on-ink:#121314;\
--shadow:rgba(0,0,0,.5)}}\
*{box-sizing:border-box}\
[hidden]{display:none!important}\
html,body{overflow-x:clip}\
body{margin:0;background:var(--bg);color:var(--ink);font:16px/1.55 var(--sans);\
-webkit-font-smoothing:antialiased;text-rendering:optimizeLegibility}\
::selection{background:color-mix(in srgb,var(--accent) 30%,transparent)}\
input,textarea{caret-color:var(--accent)}\
main{max-width:56rem;margin:0 auto;padding:2rem 1.25rem 3rem}\
header{display:flex;align-items:center;gap:.7rem;padding-bottom:1rem;margin-bottom:1rem;\
border-bottom:1px solid var(--line)}\
header img{width:32px;height:32px}\
.cog{margin:0 -.3rem 0 auto;display:flex;padding:.35rem;border-radius:var(--r);color:var(--dim)}\
.cog:hover,.cog:focus-visible{color:var(--ink);background:var(--sunk)}\
.cog svg{width:20px;height:20px}\
h1{font-size:1.35rem;margin:0;font-weight:600;letter-spacing:-.015em;line-height:1.2;\
display:flex;align-items:center;gap:.55rem;min-width:0;overflow-wrap:break-word}\
.rule{display:none}\
.sub{color:var(--dim);font-size:.875rem;margin:0 0 1rem;font-variant-numeric:tabular-nums}\
.card{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:1rem 1.1rem;margin-bottom:.75rem}\
#items>.card{margin-bottom:.5rem;padding:.85rem 1.1rem .85rem 1.25rem}\
#items>.card,.intro-review,.intro-merge,.intro-changes{position:relative;border-radius:0 var(--r) var(--r) 0}\
#items>.card::before,.intro-review::before,.intro-merge::before,.intro-changes::before{content:'';position:absolute;left:-1px;top:-1px;bottom:-1px;width:3px;background:var(--accent)}\
.intro-review::before{background:var(--c-review)}.intro-merge::before{background:var(--c-merge)}.intro-changes::before{background:var(--c-changes)}\
#items>.card:hover{background:color-mix(in srgb,var(--sunk) 55%,var(--card))}\
.card h2{font-size:1rem;margin:0 0 .25rem;font-weight:600;letter-spacing:-.005em;line-height:1.35}\
.card a{color:inherit;text-decoration:none}\
.card a:hover{text-decoration:underline;text-underline-offset:.2em;text-decoration-thickness:1px}\
.meta{color:var(--dim);font-size:.85rem;display:flex;flex-wrap:wrap;gap:.25rem 1rem;align-items:center}\
.pill{font-size:.78rem;line-height:1.3;padding:.1rem .45rem;border-radius:4px;background:var(--sunk);\
white-space:nowrap}\
.draft{background:transparent;color:var(--dim);box-shadow:inset 0 0 0 1px var(--line-2)}\
.checks-success{color:var(--ok)}.checks-pending{color:var(--warn)}\
.checks-failure{color:var(--bad)}.checks-unknown{color:var(--dim)}\
.hrow{display:flex;align-items:baseline;gap:1rem;margin:0 0 .3rem}.hrow h2{flex:1;min-width:0;margin:0}\
.diff{font-size:.78rem;color:var(--dim);white-space:nowrap;font-variant-numeric:tabular-nums;\
display:inline-flex;gap:.4rem}.add{color:var(--ok)}.del{color:var(--bad)}.files{opacity:.75}\
ul.who{display:flex;flex-wrap:wrap;gap:.2rem 1rem;margin:.4rem 0 0;padding:0;border:0;background:none;\
list-style:none;font-size:.85rem;color:var(--dim)}\
ul.who li{display:block}\
.dot{display:none}\
ul.who li:has(.dot-ok){color:var(--ok)}ul.who li:has(.dot-no){color:var(--bad)}\
.empty{background:transparent;border:1px dashed var(--line-2);border-radius:var(--r);padding:1.5rem;\
color:var(--dim);margin-bottom:.75rem}\
.empty p{margin:.2rem 0}\
footer{margin-top:2rem;color:var(--dim);font-size:.78rem;text-align:center}\
footer a,.empty a{color:var(--dim);text-underline-offset:.2em}\
footer a:hover,.empty a:hover{color:var(--ink)}\
.owl-link{white-space:nowrap}.owl-link img{vertical-align:-.2em;margin-right:.3em;border-radius:3px}\
.section{font-size:1rem;color:var(--ink);margin:2rem 0 .6rem;font-weight:600;letter-spacing:-.005em}\
.section a{font-weight:400;font-size:.875rem;color:var(--dim);text-decoration:underline;text-underline-offset:.2em;margin-left:.5rem}\
.section a:hover{color:var(--ink)}\
.row{display:flex;align-items:center;gap:.6rem;padding:.35rem 0;cursor:pointer}\
.row input{width:1rem;height:1rem;accent-color:var(--accent);flex:none}\
button{background:var(--ink);color:var(--on-ink);border:0;border-radius:var(--r);padding:.55rem 1.2rem;\
font:inherit;font-size:.92rem;font-weight:600;cursor:pointer;transition:opacity .12s}\
button:hover{opacity:.86}\
code{background:var(--sunk);padding:.08rem .3rem;border-radius:4px;font:.88em var(--mono)}\
.actions{display:flex;flex-wrap:wrap;gap:.6rem;align-items:center;margin-top:.6rem}\
main.site-main{max-width:72rem}\
.site{display:grid;grid-template-columns:13rem minmax(0,1fr);gap:2rem;align-items:start}\
.side{position:sticky;top:1rem;display:flex;flex-direction:column;gap:.1rem;font-size:.92rem}\
.side a{display:block;padding:.38rem .7rem;border-radius:var(--r);color:var(--dim);text-decoration:none}\
.side a:hover{background:var(--sunk);color:var(--ink)}\
.side a.child{padding-left:1.6rem;font-size:.88rem}\
.side a.up{color:var(--ink);font-weight:600}\
.side a.on{background:var(--card);color:var(--ink);font-weight:600;box-shadow:inset 0 0 0 1px var(--line)}\
.badge{font-size:.75rem;padding:0 .4rem;border-radius:4px;background:var(--sunk);color:var(--ink);margin-left:.35rem;\
font-variant-numeric:tabular-nums;font-weight:600}\
.pane>.block:first-child .section,.pane>.lead+.block .section{margin-top:0}\
.lead{margin:0 0 1rem}\
h1.crumbs{display:flex;flex-wrap:wrap;align-items:baseline;gap:.5rem}\
h1.crumbs a{color:var(--dim);font-weight:500;text-decoration:none}\
h1.crumbs a:hover{color:var(--ink);text-decoration:underline}\
h1.crumbs .sep{color:var(--dim);font-weight:400}\
.help{margin:.1rem 0 .5rem 1.6rem}\
fieldset{border:0;margin:0;padding:0}\
legend{font-weight:600;padding:0;margin:.2rem 0 .3rem}\
.side .up-name{display:none}\
@media(max-width:760px){.site{grid-template-columns:1fr;gap:1rem}\
.side{position:static;flex-direction:row;flex-wrap:wrap;gap:.3rem}\
.side a.child{padding-left:.7rem}\
.side .up-name{display:inline;color:var(--dim);font-weight:400}}\
.mute{display:flex;flex-wrap:wrap;gap:.35rem;align-items:center;margin-top:.55rem;font-size:.8rem;color:var(--dim)}\
.mute form{display:inline;margin:0}\
button.link{background:none;border:0;padding:0;color:var(--dim);font:inherit;font-weight:400;\
text-decoration:underline;text-underline-offset:.2em;cursor:pointer}\
button.link:hover{color:var(--ink);opacity:1}\
.mute button.link{text-decoration:none;padding:.05rem .45rem;border-radius:4px;box-shadow:inset 0 0 0 1px var(--line)}\
.mute button.link:hover{box-shadow:inset 0 0 0 1px var(--line-2);background:var(--sunk)}\
#items>.card .mute{opacity:0;transition:opacity .12s}\
#items>.card:hover .mute,#items>.card:focus-within .mute,#items>.muted-head~.card .mute{opacity:1}\
@media(hover:none){#items>.card .mute{opacity:1}}\
.muted-head{margin-top:1.6rem}\
.path{display:flex;flex-wrap:wrap;gap:.5rem;align-items:center;margin:.5rem 0 0;font-size:.9rem}\
.path span{color:var(--dim);flex:0 0 auto}\
.path input{flex:1 1 16rem;min-width:0;font:inherit;padding:.35rem .5rem;border:1px solid var(--line);\
border-radius:var(--r);background:var(--card);color:inherit}\
.path input:focus{outline:2px solid color-mix(in srgb,var(--accent) 55%,transparent);outline-offset:0;border-color:transparent}\
.dry{margin:.6rem 0 0;padding:.6rem .7rem;background:var(--sunk);border:0;\
border-radius:var(--r);font:.82rem/1.5 var(--mono);\
white-space:pre-wrap;overflow-wrap:anywhere;color:var(--dim)}\
.actions form{margin:0}\
.auto .save{display:none}\
.gate-lead{margin:.6rem 0 .4rem}\
.gates-fold>summary{list-style:none;cursor:pointer;display:flex;flex-wrap:wrap;align-items:center;gap:.3rem .8rem}\
.gates-fold>summary::-webkit-details-marker{display:none}\
.gates-fold>summary::before{content:'';width:.45rem;height:.45rem;border-right:2px solid var(--dim);border-bottom:2px solid var(--dim);transform:rotate(-45deg);transition:transform .15s;flex:none}\
.gates-fold[open]>summary::before{transform:rotate(45deg)}\
.gates-sum{flex:1 1 16rem;min-width:0}\
.gates-count{font-size:.8rem;color:var(--dim);font-variant-numeric:tabular-nums;white-space:nowrap}\
@media(prefers-reduced-motion:reduce){.gates-fold>summary::before{transition:none}}\
.bar-mark{display:inline-block;width:.6em;height:.6em;border-radius:2px;margin-right:.5em;vertical-align:.02em}\
.bar-merge{background:var(--c-merge)}\
.bar-review{background:var(--c-review)}\
.bar-changes{background:var(--c-changes)}\
.gates-review .gate.end .gate-node{background:var(--c-review)}\
.gates-changes .gate.end .gate-node{background:var(--c-changes)}\
.gates{list-style:none;margin:0;padding:0}\
.gate:empty{display:none}\
.gate{position:relative;display:grid;grid-template-columns:1.75rem minmax(0,1fr) auto;column-gap:.7rem;align-items:center;padding:.5rem 0}\
.gate::before{content:'';position:absolute;left:.875rem;top:0;bottom:0;width:2px;margin-left:-1px;background:var(--line)}\
.gate:first-child::before{top:50%}.gate.end::before{bottom:50%}\
.gate-row{display:contents;cursor:pointer}\
.gate-node,.gate input{grid-column:1;justify-self:center;position:relative;z-index:1;margin:0}\
.gate-node{width:.7rem;height:.7rem;border-radius:50%;background:var(--dim);box-shadow:0 0 0 4px var(--card)}\
.gate input{width:1.05rem;height:1.05rem;accent-color:var(--accent);box-shadow:0 0 0 4px var(--card);cursor:pointer}\
.gate-text{grid-column:2;font-weight:500}\
.gate-title{grid-column:2;display:flex;flex-wrap:wrap;align-items:center;gap:.25rem .5rem;min-width:0}\
.gate-portal{font-size:.75rem;padding:.02rem .4rem;border-radius:4px;background:var(--sunk);color:var(--dim)}\
.gate.fixed .gate-text{color:var(--dim);font-weight:400}\
.gate-else{grid-column:3;font-size:.78rem;padding:.05rem .45rem;border-radius:4px;border:1px solid var(--line);color:var(--dim);white-space:nowrap}\
.else-amber{color:var(--warn);border-color:var(--warn)}\
.gate-help{grid-column:2/4;margin:.1rem 0 0}\
.gate.end .gate-node{width:1rem;height:1rem;background:var(--accent)}\
.gate.end .gate-text{font-weight:650}\
.gate:has(input:not(:checked)) .gate-text{color:var(--dim);text-decoration:line-through}\
.gate:has(input:not(:checked)) .gate-else,.gate:has(input:not(:checked)) .gate-help{opacity:.4}\
.gate:has(input:not(:checked))::before{background:repeating-linear-gradient(to bottom,var(--line) 0 4px,transparent 4px 8px)}\
.chips{display:flex;flex-wrap:wrap;gap:.4rem;margin-bottom:.5rem}\
.chip{font-size:.82rem;padding:.1rem .5rem;border-radius:4px;border:1px solid var(--line)}\
.chip-ok::before{content:'✓ ';color:var(--ok)}\
.chip-no{color:var(--bad);border-color:var(--bad)}\
.client-card .head{display:flex;align-items:center;gap:.5rem;flex-wrap:wrap}\
.tag{font-size:.8rem;line-height:1.3;padding:.08rem .45rem;border-radius:4px;font-weight:500}\
.tag-ok{background:color-mix(in srgb,var(--ok) 18%,transparent);color:var(--ok)}\
.tag-no{background:color-mix(in srgb,var(--bad) 18%,transparent);color:var(--bad)}\
label:has(>input[name=agentsDeleteMerged])::after,label:has(>input[name=agentsClient][value=orca])::after,\
label:has(>input[name=agentsClient][value=claude-desktop])::after{content:'Experimental';\
font-size:.8rem;font-weight:400;color:var(--warn);margin-left:.5rem}\
details.fold>summary{display:flex;align-items:baseline;gap:.8rem;cursor:pointer;list-style:none}\
details.fold>summary::-webkit-details-marker{display:none}\
details.fold>summary::before{content:\"\u{25b8}\";color:var(--dim);transition:transform .15s}\
details.fold[open]>summary::before{transform:rotate(90deg)}\
details.fold>summary h3{margin:0;font-size:1rem}\
.prs{width:100%;border-collapse:collapse;font-size:.88rem;margin-top:.5rem}\
.prs td{padding:.4rem .3rem;border-top:1px solid var(--line);vertical-align:middle}\
.prs td.bar{color:var(--dim);font-size:.78rem;white-space:nowrap}\
.prs td.press{text-align:right;white-space:nowrap}\
.prs .st.ok{color:var(--ok)}.prs .st.bad{color:var(--bad)}.prs .st.wait{color:var(--warn)}.prs .st.seen{color:var(--dim)}\
.prnote{display:block;color:var(--dim);font-size:.8rem;overflow-wrap:anywhere}\
.prs button.ghost{padding:.2rem .7rem;font-size:.8rem}\
pre.activity{font-size:.78rem;max-height:20rem;overflow:auto;white-space:pre-wrap;overflow-wrap:anywhere;margin:.5rem 0 0;color:var(--dim)}\
.alert{display:flex;gap:.7rem;align-items:flex-start;color:var(--ink);background:color-mix(in srgb,var(--bad) 6%,var(--card));border:1px solid color-mix(in srgb,var(--bad) 28%,var(--line));border-radius:var(--r)}\
.card .alert{margin:.8rem -1.1rem -1rem;padding:.8rem 1.1rem;border:0;border-top:1px solid color-mix(in srgb,var(--bad) 25%,var(--line));border-radius:0 0 var(--r) var(--r)}\
.alert-icon{flex:none;color:var(--bad);margin-top:.1rem}\
.alert-body{flex:1;min-width:0}\
.alert-title{display:block;font-weight:650;color:var(--bad)}\
.alert-lead{margin:.1rem 0 0;color:var(--dim);font-size:.88rem}\
.alert ul{list-style:none;margin:.6rem 0 0;padding:0;display:grid;gap:.4rem}\
.alert ul{gap:0}\
.alert li{display:flex;flex-wrap:wrap;gap:.4rem .8rem;align-items:center;justify-content:space-between;padding:.45rem 0;border-top:1px solid color-mix(in srgb,var(--bad) 18%,var(--line));font-size:.9rem}\
.alert li span{flex:1 1 18rem;min-width:0;overflow-wrap:anywhere}\
.alert a.fix,.alert a.fix:hover{flex:none;color:var(--bad);border:1px solid currentColor;border-radius:var(--r);padding:.15rem .7rem;font-size:.82rem;font-weight:600;text-decoration:none;white-space:nowrap}\
.alert a.fix:hover{background:var(--bad);color:var(--card)}\
.alert a.fix:focus-visible{outline:2px solid var(--bad);outline-offset:2px}\
.path.bad span{color:var(--bad);font-weight:600}\
.path.bad input{border-color:var(--bad);background:color-mix(in srgb,var(--bad) 6%,var(--bg))}\
.path.bad input:focus{outline:2px solid color-mix(in srgb,var(--bad) 45%,transparent);outline-offset:1px}\
.path.bad:target input{box-shadow:0 0 0 3px color-mix(in srgb,var(--bad) 30%,transparent)}\
[id^=field-]{scroll-margin-top:1.5rem}\
.why{display:flex;gap:.45rem;align-items:flex-start;color:var(--bad);margin:.35rem 0 0 1.6rem;overflow-wrap:anywhere}\
.why::before{content:'!';flex:none;display:inline-grid;place-items:center;width:1.05rem;height:1.05rem;margin-top:.08rem;border-radius:50%;background:var(--bad);color:var(--card);font-weight:700;font-size:.72rem;line-height:1}\
.portal-status.status-bad{color:var(--bad);font-weight:600}\
.chip-no::before{content:'✗ '}\
.prompts{margin-top:.6rem}\
details.prompt{border-top:1px solid var(--line);padding:.55rem 0}\
details.prompt:last-child{border-bottom:1px solid var(--line)}\
details.prompt summary{cursor:pointer;display:flex;align-items:center;gap:.5rem}\
details.prompt textarea{margin:.6rem 0 0}\
.who{position:relative;display:flex;flex-wrap:wrap;gap:.35rem;align-items:center;margin:.5rem 0 0;padding:.3rem .4rem;\
border:1px solid var(--line);border-radius:var(--r);background:var(--card);font-size:.9rem}\
.who .spin{display:none;position:absolute;right:.55rem;top:50%;width:.85rem;height:.85rem;margin-top:-.425rem;\
border:2px solid var(--line);border-top-color:var(--accent);border-radius:50%;animation:spin .7s linear infinite}\
.who.busy .spin{display:block}\
.who.busy{padding-right:1.8rem}\
@keyframes spin{to{transform:rotate(360deg)}}\
@media(prefers-reduced-motion:reduce){.who .spin{animation-duration:2.4s}}\
.who>input{flex:1 1 10rem;min-width:0;border:0;outline:0;background:none;color:inherit;font:inherit;padding:.2rem}\
.chip{display:inline-flex;align-items:center;gap:.15rem;padding:.05rem .15rem .05rem .5rem;border:0;\
border-radius:4px;background:var(--sunk)}\
.chip a{color:inherit;text-decoration:none}\
.chip a:hover{text-decoration:underline}\
.chip button{border:0;background:none;color:var(--dim);cursor:pointer;font:inherit;padding:0 .3rem}\
.chip button:hover{color:var(--ink)}\
.drop{position:absolute;left:0;right:0;top:100%;margin-top:.25rem;border:1px solid var(--line-2);border-radius:var(--r);\
background:var(--card);box-shadow:0 4px 12px var(--shadow);z-index:5;overflow:hidden}\
.drop .group{margin:0;padding:.4rem .7rem .1rem;font-size:.78rem;color:var(--dim)}\
.drop .opt{display:flex;gap:.5rem;align-items:baseline;padding:.35rem .7rem;cursor:pointer}\
.drop .opt span{color:var(--dim);font-size:.85rem}\
.drop .opt.on{background:var(--sunk)}\
.boxes{display:grid;grid-template-columns:repeat(auto-fill,minmax(13rem,1fr));gap:0 1rem;margin:.2rem 0 0 1.6rem}\
.save-line{color:var(--dim);font-size:.85rem}\
.auto .actions{margin-top:.3rem}\
.auto .actions:has(.save-line:empty){display:none}\
.actions.auto:has(.save-line:empty){display:none}\
.small{padding:.4rem 1rem;font-size:.9rem}\
.card a.ghost,a.ghost,button.ghost{display:inline-flex;align-items:center;gap:.4rem;padding:.4rem .9rem;font-size:.9rem;\
font-weight:500;border:1px solid var(--line-2);border-radius:var(--r);background:var(--card);color:var(--ink);\
text-decoration:none}\
.card a.ghost:hover,a.ghost:hover,button.ghost:hover{background:var(--sunk);text-decoration:none;opacity:1}\
a.ghost svg{width:1rem;height:1rem;flex:none}\
textarea{display:block;box-sizing:border-box;width:100%;min-height:14rem;margin:.3rem 0 1rem;\
padding:.6rem .7rem;border:1px solid var(--line);border-radius:var(--r);background:var(--card);color:inherit;\
font:.88rem/1.5 var(--mono);resize:vertical}\
textarea:focus{outline:2px solid color-mix(in srgb,var(--accent) 55%,transparent);outline-offset:0;border-color:transparent}\
.portal-head{display:flex;flex-wrap:wrap;align-items:baseline;gap:.25rem .75rem}\
.portal-status{color:var(--dim);font-size:.9rem}\
.portal-card[data-state=signing_in] .portal-status{color:var(--ink)}\
.sign-in{display:grid;gap:.55rem;margin-top:.75rem}\
.sign-in-text{margin:0}\
.code-row{display:flex;flex-wrap:wrap;gap:.6rem;align-items:center}\
.device-code{display:inline-block;min-width:10ch;text-align:center;padding:.45rem .8rem;border:1px solid var(--line);\
border-radius:var(--r);background:var(--sunk);font:700 1.6rem/1.25 var(--mono);\
letter-spacing:.12em;font-variant-numeric:tabular-nums;user-select:all}\
.device-code.pending{color:var(--dim);animation:breathe 1.6s ease-in-out infinite}\
@keyframes breathe{50%{opacity:.4}}\
@media(prefers-reduced-motion:reduce){.device-code.pending{animation:none}}\
.sign-in-foot{display:flex;flex-wrap:wrap;gap:1rem;align-items:center;color:var(--dim);font-size:.85rem}\
.sign-in-foot form{margin:0}\
.expiry{font-variant-numeric:tabular-nums}\
.expiry:empty{display:none}\
.sign-in-error{margin:.5rem 0 0;color:var(--bad);font-size:.9rem}\
button:disabled{opacity:.45;cursor:default}\
button:focus-visible,a:focus-visible{outline:2px solid var(--accent);outline-offset:2px}\
.portal{font-size:1rem;font-weight:600;margin:1.75rem 0 .6rem}\
.intro{display:flex;gap:1rem;align-items:flex-start}.intro h3{font-size:1rem;margin:0;font-weight:600}\
.intro p{margin:.1rem 0 0;color:var(--dim);font-size:.9rem}\
.intro .mark,.how .big{flex:none;background:var(--mark)}.intro .mark{padding:6px;border-radius:8px}\
.act{display:flex;flex-wrap:wrap;align-items:center;gap:.35rem;margin-top:.55rem;font-size:.85rem}\
.act b{font-weight:600;margin-right:.2rem}.act .s{color:var(--dim)}\
.act .k{padding:.05rem .45rem;border:0;border-radius:4px;background:var(--sunk);white-space:nowrap}\
.how{display:flex;flex-wrap:wrap;gap:1.5rem;align-items:center;justify-content:center;padding:1.2rem}\
.how .big{padding:10px;border-radius:12px}.how .arrow{font-size:1.6rem;color:var(--dim)}\
.menu{min-width:15rem;background:var(--card);border:1px solid var(--line-2);border-radius:var(--r);padding:.3rem 0;\
box-shadow:0 4px 12px var(--shadow);font-size:.88rem}.menu div{padding:.3rem .9rem}\
.menu hr{border:0;border-top:1px solid var(--line);margin:.3rem 0}\
.menu .hi{background:color-mix(in srgb,var(--c-changes) 18%,transparent)}\
.how-text{flex:1 1 16rem;min-width:0}.how-text h2{margin:0 0 .3rem;font-size:1.05rem}\
.how-text p{margin:0 0 .4rem;color:var(--dim);font-size:.9rem}\
.steps{margin:0;padding-left:1.2rem;color:var(--dim);font-size:.9rem}.steps li{margin:.25rem 0}\
.steps b{color:var(--ink)}.welcome-next{justify-content:center;margin-top:1.4rem}\
.onboard-step{font-size:.875rem;color:var(--dim);margin:0 0 .3rem}\
.checks{list-style:none;margin:0;padding:0;display:grid;gap:0;border:1px solid var(--line);border-radius:var(--r);\
background:var(--card);overflow:hidden}\
.check{display:flex;gap:.8rem;align-items:flex-start;padding:.9rem 1.1rem;background:var(--card)}\
.check+.check{border-top:1px solid var(--line)}\
.check .st{flex:none;width:1.4rem;height:1.4rem;border-radius:50%;display:grid;place-items:center;\
font-size:.8rem;font-weight:700;color:var(--on-ink);margin-top:.1rem}\
.check.ok .st{background:var(--ok)}.check.no .st{background:var(--bad)}\
.check.wait .st{background:var(--line);color:var(--dim)}\
.check.rec .st{background:transparent;border:2px solid var(--line);color:var(--dim)}\
.check h3{margin:0;font-size:1rem}.check p{margin:.15rem 0 0;color:var(--dim);font-size:.9rem}\
.check .body{flex:1;min-width:0}.check .do{margin-top:.6rem;display:flex;gap:.6rem;flex-wrap:wrap;align-items:center}\
.rec-tag{font-size:.8rem;font-weight:500;color:var(--ok);background:color-mix(in srgb,var(--ok) 12%,transparent);\
border-radius:4px;padding:.05rem .45rem;margin-right:.5rem;vertical-align:.05em}\
.next{display:flex;justify-content:flex-end;align-items:center;gap:1rem;margin-top:1.2rem}\
a.button{display:inline-block;background:var(--ink);color:var(--on-ink);border-radius:var(--r);\
padding:.55rem 1.2rem;font-size:.92rem;font-weight:600;text-decoration:none}\
a.button:hover{opacity:.86}\
@media(prefers-reduced-motion:reduce){button,#items>.card .mute{transition:none}}";

/// One axis's whole page.
///
/// `entries` carries the distinction the whole page is built around: `None` is "no confirmed list" —
/// the axis is off, has never answered, or the track gave up — and `Some(&[])` is a confirmed empty.
/// Rendering the first as "0 pull requests" would assert something GitHoot does not know, which is
/// the one thing this codebase refuses to do.
///
/// `now_unix` is injected rather than read from the clock, the same trick `github::classify_with`
/// uses, so every age string on the page is assertable.
/// How often the page asks whether anything has changed, in milliseconds.
///
/// Short, because asking is nearly free: the request is conditional, so between polls the answer is
/// a bodyless `304`. It never reaches GitHub — it reads what the poll loop last stored — so the only
/// cost of asking often is a few bytes over loopback.
const REFRESH_MS: u32 = 5_000;

/// The one script on the page.
///
/// Deliberately small enough to read in full, because it is the only executable thing GitHoot serves
/// and it runs under a CSP that names it by nonce. It fetches, compares, and swaps — no framework,
/// no dependencies, no state beyond the last items it saw.
///
/// Three things in it are not obvious:
///
/// - **The age is computed here, not sent.** That is what makes a real `304` honest: "as of 47 s
///   ago" changes every second, so a response carrying it could never be unchanged, and the server
///   would have to resend the whole list every few seconds to keep one line current. Instead the
///   server sends how old the data was *when it answered*, the page anchors a local clock to that,
///   and the age ticks on with no request at all.
/// - **The list is replaced only when the server actually sends a new one.** Rebuilding it would
///   drop hover, focus and any text selection inside, for cards that usually have not moved.
/// - **It stops after a run of failures.** When GitHoot quits, this tab would otherwise poll a dead
///   port for as long as it stays open.
/// - **It pauses while the tab is hidden**, and catches up the moment it is shown again, so a
///   forgotten tab costs nothing.
const REFRESH_SCRIPT: &str = "(function(){var asof=document.getElementById('asof'),count=document.getElementById('count'),items=document.getElementById('items');var url=location.pathname.replace(/\\/$/,'')+'/items',tag=null,base=null,fails=0,timer;function ago(s){return s<60?s+' s':s<3600?((s/60)|0)+' m':s<86400?((s/3600)|0)+' h':((s/86400)|0)+' d';}function paint(){asof.textContent=base===null?'not polled yet':'as of '+ago(Math.max(0,(Date.now()-base)/1000|0))+' ago';}function tick(){if(document.hidden)return;fetch(url,{cache:'no-store',headers:tag?{'If-None-Match':tag}:{}}).then(function(r){if(r.status===304){paint();return null;}if(!r.ok)throw 0;tag=r.headers.get('ETag');return r.json();}).then(function(j){fails=0;if(!j)return;base=j.age===null?null:Date.now()-j.age*1000;count.textContent=j.count;items.innerHTML=j.items;paint();}).catch(function(){if(++fails>=5){clearInterval(timer);asof.textContent='GitHoot is not running';}});}timer=setInterval(tick,REFRESH_MS);document.addEventListener('visibilitychange',function(){if(!document.hidden)tick();});tick();})();";

/// The count half of the summary line, as plain text — the script sets it with `textContent`.
///
/// Separate from the age because the two change on different clocks: the count only when a poll
/// publishes, the age every second. Keeping them apart is what lets the age tick locally while the
/// server answers `304`.
fn count_text(groups: &[PortalGroup], mutes: Option<&Mutes>) -> String {
    // Only confirmed lists are counted, and a page with none confirmed says nothing rather than "0".
    // Muted pull requests are listed but not counted, the same as on the icon.
    let confirmed: Vec<usize> = groups
        .iter()
        .filter_map(|g| g.entries.map(|list| list.iter().filter(|e| mutes.and_then(|m| m.of(e)).is_none()).count()))
        .collect();
    if confirmed.is_empty() {
        String::new()
    } else {
        format!("{} pull request(s) · ", confirmed.iter().sum::<usize>())
    }
}

/// The age half, rendered server-side for the first paint. The script takes over after that.
fn age_text(polled: Option<Duration>) -> String {
    match polled {
        Some(d) => format!("as of {} ago", age_of(d)),
        None => "not polled yet".to_string(),
    }
}

/// The cards, or whichever empty state applies. Shared by the page and the refresh fragment, so the
/// two can never render the list differently.
///
/// One group renders bare, as the page always did. Several get a heading each, so a card can be
/// placed, and each its own empty state, so "nothing here" is said per portal rather than once for
/// all of them. No groups at all — nothing configured, or nothing published yet — is the "not
/// known" state with nowhere to send anyone.
fn items(axis: PrAxis, groups: &[PortalGroup], now_unix: u64, mutes: Option<&Mutes>) -> String {
    match groups {
        [] => "<div class=\"empty\"><p>This list is <strong>not known</strong> right now — GitHoot has \
               no answer it still stands behind for this bar.</p></div>\n"
            .to_string(),
        [one] => group_items(axis, one, now_unix, mutes),
        many => many
            .iter()
            .map(|g| {
                format!(
                    "<h2 class=\"portal\">{}</h2>\n{}",
                    esc(&g.info.display_name),
                    group_items(axis, g, now_unix, mutes)
                )
            })
            .collect(),
    }
}

/// One portal's cards, or its empty state, with its own inbox as the way out.
fn group_items(axis: PrAxis, g: &PortalGroup, now_unix: u64, mutes: Option<&Mutes>) -> String {
    let inbox = || {
        portal_link(
            &g.info.link_prefix,
            &g.info.inbox_url,
            &format!("Open your pull requests on {}", g.info.display_name),
        )
    };
    match g.entries {
        // No confirmed list. Say that, and offer somewhere to go rather than a dead end.
        None => format!(
            "<div class=\"empty\"><p>This list is <strong>not known</strong> right now — GitHoot has \
             no answer it still stands behind for this bar.</p><p>{}</p></div>\n",
            inbox()
        ),
        Some(list) => {
            let (held, active): (Vec<&PrEntry>, Vec<&PrEntry>) =
                newest_first(list).into_iter().partition(|e| mutes.and_then(|m| m.of(e)).is_some());
            let mut h = if active.is_empty() {
                format!("<div class=\"empty\"><p>Nothing here right now.</p><p>{}</p></div>\n", inbox())
            } else {
                active.iter().map(|e| card(e, axis, &g.info.link_prefix, now_unix, &mute_links(mutes, e))).collect()
            };
            // At the bottom and under a heading of its own: still on the page, so nothing is hidden,
            // but out of the way of what actually needs you.
            if !held.is_empty() {
                h.push_str(&format!(
                    "<h2 class=\"section muted-head\">Muted <a href=\"/{}/muted\">all muted</a></h2>\n",
                    esc(mutes.map_or("", |m| m.token))
                ));
                for e in held {
                    h.push_str(&card(e, axis, &g.info.link_prefix, now_unix, &mute_links(mutes, e)));
                }
            }
            h
        }
    }
}

/// "Mute for [3 days] [7 days] [30 days]", or "Muted, back in 5 days [Unmute]".
///
/// Forms styled as links, not links: a mute changes state, so it is a `POST` behind the same `Origin`
/// check as every other write, and a `GET` that a prefetcher could follow must never mute anything.
fn mute_links(mutes: Option<&Mutes>, e: &PrEntry) -> String {
    let Some(m) = mutes else { return String::new() };
    let form = |days: u64, label: &str| {
        format!(
            "<form method=\"post\" action=\"/{}/{}/mute\"><input type=\"hidden\" name=\"key\" value=\"{}\">\
             <input type=\"hidden\" name=\"days\" value=\"{days}\"><button class=\"link\" type=\"submit\">{label}</button></form>",
            esc(m.token),
            m.axis.slug(),
            esc(e.key()),
        )
    };
    match m.of(e) {
        None => format!(
            "<div class=\"mute\">Mute for {} {} {}</div>",
            form(3, "3 days"),
            form(7, "7 days"),
            form(30, "30 days")
        ),
        Some(until) => format!(
            "<div class=\"mute\">Muted, back in {} {}</div>",
            esc(&crate::mute::remaining(until, m.now_unix)),
            form(0, "Unmute")
        ),
    }
}

/// What the refresh fetches: the age line and the list, kept apart so only what changed is replaced.
///
/// JSON rather than a bare HTML fragment precisely so the two can travel separately. `serde_json`
/// does the escaping, which is what makes it safe to build by hand from strings that already contain
/// markup.
pub fn items_json(axis: PrAxis, groups: &[PortalGroup], polled: Option<Duration>, now_unix: u64, mutes: Option<&Mutes>) -> String {
    serde_json::json!({
        // How old the data was *at this instant*, not a rendered age. The page anchors its own clock
        // to it, so the line keeps counting between polls without asking again.
        "age": polled.map(|d| d.as_secs()),
        "count": count_text(groups, mutes),
        "items": items(axis, groups, now_unix, mutes),
    })
    .to_string()
}

pub fn axis_page(
    axis: PrAxis,
    groups: &[PortalGroup],
    polled: Option<Duration>,
    token: &str,
    now_unix: u64,
    nonce: &str,
    mutes: Option<&Mutes>,
) -> String {
    let mut h = String::with_capacity(4096);
    let title = heading(axis);

    h.push_str("<!doctype html>\n<html lang=\"en\">\n<head>\n");
    h.push_str("<meta charset=\"utf-8\">\n");
    h.push_str("<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n");
    // Belt and braces with the `Referrer-Policy` header: without either, the first click through to
    // github.com hands GitHub this page's URL, token included.
    // `same-origin`, not `no-referrer`: under `no-referrer` a form POST carries `Origin: null` and the
    // mute links would be refused by the CSRF check. Nothing reaches github.com either way, because
    // `same-origin` sends nothing cross-origin and every outbound link carries `rel="noreferrer"`.
    h.push_str("<meta name=\"referrer\" content=\"same-origin\">\n");
    h.push_str(&format!("<title>{} — GitHoot</title>\n", esc(title)));
    h.push_str(&format!("<link rel=\"icon\" href=\"/{}/owl.png\">\n", esc(token)));
    // The accent goes last: later wins, and this is the only definition of `--accent` there is.
    h.push_str(&format!("<style>{STYLESHEET}\n:root{{--accent:{}}}</style>\n", accent(axis)));
    h.push_str("</head>\n<body>\n<main>\n");

    h.push_str(&format!(
        "<header><img src=\"/{t}/owl.png\" alt=\"\" width=\"36\" height=\"36\"><h1>{}</h1>\
         <a class=\"cog\" href=\"/{t}/{}\" aria-label=\"Settings\" title=\"Settings\">{}</a></header>\n",
        esc(title),
        crate::ui::Place::General.path(),
        crate::ui::GEAR,
        t = esc(token),
    ));

    h.push_str(&format!(
        "<p class=\"sub\"><span id=\"count\">{}</span><span id=\"asof\">{}</span></p>\n",
        esc(&count_text(groups, mutes)),
        esc(&age_text(polled))
    ));
    h.push_str("<div class=\"gate\"></div>\n");
    h.push_str(&format!("<div id=\"items\">{}</div>\n", items(axis, groups, now_unix, mutes)));

    // One link per portal, the first portal's first. With none there is nowhere to send anyone.
    let inboxes: Vec<String> = groups
        .iter()
        .map(|g| {
            portal_link(
                &g.info.link_prefix,
                &g.info.inbox_url,
                &format!("Your pull requests on {}", g.info.display_name),
            )
        })
        .collect();
    // The footer already names GitHoot, so the name is the link to where it lives; see `page_end`.
    h.push_str(&format!(
        "<footer>Rendered locally by {} from its last poll, and kept current without a reload.",
        owl_link(token)
    ));
    for inbox in inboxes {
        h.push_str(&format!(" · {inbox}"));
    }
    h.push_str("</footer>\n");
    h.push_str(&format!(
        "<script nonce=\"{}\">{}</script>\n",
        esc(nonce),
        REFRESH_SCRIPT.replace("REFRESH_MS", &REFRESH_MS.to_string())
    ));
    h.push_str(PAGE_CLOSE);
    h
}

/// The entries in the order the page shows them: most recently updated first.
///
/// Sorted here rather than trusted from the poll, because GitHub's search answers in **"best match"
/// relevance** order whenever the query names no sort — and none of the three does. For queries this
/// narrow that ordering is effectively arbitrary, so the same pull requests could come back in a
/// different order on the next poll and the list would shuffle under the reader between two reloads.
/// A list you are meant to scan has to sit still.
///
/// Done on the rendered copy, not on what the poll stored: the order is a presentation decision, and
/// `scheduler`'s snapshot stays exactly what GitHub said.
///
/// An entry with no `updatedAt` sorts **last**. Treating a missing date as the epoch would be the
/// other obvious choice and it is the wrong one: it puts the entry GitHoot knows least about at the
/// bottom either way, but only this way round does it stay out of the top of the list, which is the
/// part anyone actually reads.
fn newest_first(list: &[PrEntry]) -> Vec<&PrEntry> {
    let mut sorted: Vec<&PrEntry> = list.iter().collect();
    // `sort_by_key` cannot borrow from the element, so this is `sort_by` with the same comparison.
    // Stable, so pull requests sharing a timestamp keep GitHub's relative order rather than swapping.
    sorted.sort_by(|a, b| {
        let key = |e: &PrEntry| e.updated_at.as_deref().and_then(unix_from_iso);
        match (key(a), key(b)) {
            (Some(x), Some(y)) => y.cmp(&x),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
    });
    sorted
}

/// What the settings route says when `serve::install` was never called.
pub fn settings_unavailable(token: &str) -> String {
    let mut h = shell("Settings", crate::icons::css_hex(crate::icons::REVIEW_DOT_COLOR), token, None);
    h.push_str("<div class=\"empty\">Settings are not available in this run.</div>\n");
    h.push_str(&page_end(token));
    h
}

/// The tags `shell_with` opened.
pub(crate) const PAGE_CLOSE: &str = "</main>\n</body>\n</html>\n";

/// The owl and the name, linked to where GitHoot lives, so a page found in a tab days later says
/// what made it. One link for every page, so every footer wears it the same way.
pub(crate) fn owl_link(token: &str) -> String {
    format!(
        "<a class=\"owl-link\" href=\"{}\" rel=\"noreferrer\">\
         <img src=\"/{}/owl.png\" alt=\"\" width=\"14\" height=\"14\">GitHoot</a>",
        crate::update::REPOSITORY_URL,
        esc(token)
    )
}

/// How a page without a footer of its own ends: one holding only the owl link. The PR pages carry
/// it in their own footer instead.
pub(crate) fn page_end(token: &str) -> String {
    format!("<footer>{}</footer>\n{PAGE_CLOSE}", owl_link(token))
}

/// Everything both kinds of page share: head, stylesheet, owl and heading.
/// `refresh_secs` makes the page reload itself, the one way a page with no script can follow
/// something changing on the poll thread. Used only while a sign-in is running.
fn shell(title: &str, accent: String, token: &str, refresh: Option<(u32, &str)>) -> String {
    shell_with(title, accent, token, refresh.map(|(secs, path)| (secs, path.to_string())), "", None)
}

/// `shell`, with a class on `main` and, optionally, a heading of the caller's own: the settings site
/// uses them for its wider, two-column layout and its breadcrumb title. `heading` is HTML the caller
/// has already escaped; `title` is still plain text, for the browser tab.
pub(crate) fn shell_with(
    title: &str,
    accent: String,
    token: &str,
    refresh: Option<(u32, String)>,
    main_class: &str,
    heading: Option<&str>,
) -> String {
    let mut h = String::with_capacity(4096);
    h.push_str("<!doctype html>\n<html lang=\"en\">\n<head>\n");
    h.push_str("<meta charset=\"utf-8\">\n");
    if let Some((secs, path)) = refresh {
        // To the plain address, so a `?signin=` marker from a redirect is carried exactly once and
        // the page does not reload forever on the strength of a click long finished.
        h.push_str(&format!(
            "<meta http-equiv=\"refresh\" content=\"{secs};url=/{}/{path}\">\n",
            esc(token)
        ));
    }
    h.push_str("<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n");
    // `same-origin`, not `no-referrer`: the latter also nulls the `Origin` header on this page's own
    // form POST, which is the CSRF check's only evidence. See `serve::Referrer`.
    h.push_str("<meta name=\"referrer\" content=\"same-origin\">\n");
    h.push_str(&format!("<title>{} — GitHoot</title>\n", esc(title)));
    h.push_str(&format!("<link rel=\"icon\" href=\"/{}/owl.png\">\n", esc(token)));
    h.push_str(&format!("<style>{STYLESHEET}\n:root{{--accent:{accent}}}</style>\n"));
    if main_class.is_empty() {
        h.push_str("</head>\n<body>\n<main>\n");
    } else {
        h.push_str(&format!("</head>\n<body>\n<main class=\"{}\">\n", esc(main_class)));
    }
    let heading = heading.map(str::to_string).unwrap_or_else(|| format!("<h1>{}</h1>", esc(title)));
    h.push_str(&format!(
        "<header><img src=\"/{}/owl.png\" alt=\"\" width=\"36\" height=\"36\">{heading}</header>\n",
        esc(token),
    ));
    h.push_str("<div class=\"gate\"></div>\n");
    h
}

/// A `Duration` as the same short form `age` produces, for the "as of" line.
fn age_of(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} m", s / 60),
        3600..=86_399 => format!("{} h", s / 3600),
        _ => format!("{} d", s / 86_400),
    }
}

/// An outbound link. Every one on this page goes through here, so `noreferrer` cannot be forgotten on
/// one of them — and it is the load-bearing half: without it the click hands GitHub this page's URL,
/// token included, in the `Referer` header.
///
/// No `target="_blank"`. Links replace the page, because opening a tab per click is the habit this
/// page exists to get away from, and the back button is a better way back to the list than a pile of
/// tabs. `noopener` goes with `_blank`: it exists to deny the opened tab a handle back to this one,
/// and a same-window navigation has no opened tab to deny.
fn portal_link(prefix: &str, url: &str, text: &str) -> String {
    match safe_url(url, prefix) {
        Some(safe) => {
            format!("<a href=\"{}\" rel=\"noreferrer\">{}</a>", esc(safe), esc(text))
        }
        None => esc(text),
    }
}

/// One pull request.
pub(crate) fn card(e: &PrEntry, axis: PrAxis, link_prefix: &str, now_unix: u64, actions: &str) -> String {
    let title = e.title.as_deref().unwrap_or("(untitled)");
    // A URL that is not the portal's own is shown but not offered as a link — see `safe_url`.
    let headline = match safe_url(&e.url, link_prefix) {
        Some(url) => format!("<a href=\"{}\" rel=\"noreferrer\">{}</a>", esc(url), esc(title)),
        None => esc(title),
    };

    let mut meta = String::new();
    let where_ = match (e.repo.as_deref(), e.number) {
        (Some(repo), Some(n)) => format!("{repo} #{n}"),
        (Some(repo), None) => repo.to_string(),
        (None, Some(n)) => format!("#{n}"),
        (None, None) => String::new(),
    };
    if !where_.is_empty() {
        meta.push_str(&format!("<span>{}</span>", esc(&where_)));
    }
    if let Some(author) = &e.author {
        meta.push_str(&format!("<span>{}</span>", esc(author)));
    }
    if let Some(updated) = &e.updated_at {
        meta.push_str(&format!("<span>updated {}</span>", esc(&age(updated, now_unix))));
    }
    if e.is_draft {
        meta.push_str("<span class=\"pill draft\">Draft</span>");
    }
    // Load-bearing, not decoration: a conflict and Copilot's comments are two of the three reasons a
    // pull request is on the work-required page at all, and neither leaves a review verdict behind.
    // Without these the list shows rows it cannot explain.
    if e.conflicting {
        meta.push_str("<span class=\"pill checks-failure\">Merge conflict</span>");
    }
    if let Some(bot) = &e.bot_review {
        let plural = if bot.unresolved == 1 { "" } else { "s" };
        meta.push_str(&format!(
            "<span class=\"pill checks-pending\">{} unresolved {} comment{plural}</span>",
            bot.unresolved,
            esc(&bot.name)
        ));
    }
    let (class, words) = checks_pill(e.checks);
    meta.push_str(&format!("<span class=\"pill {class}\">{words}</span>"));

    let mut who = String::new();
    for v in &e.verdicts {
        let (dot, what) = match v.state {
            ReviewState::Approved => ("dot-ok", "approved"),
            ReviewState::ChangesRequested => ("dot-no", "requested changes"),
        };
        who.push_str(&format!(
            "<li><span class=\"dot {dot}\"></span>{} {what}</li>",
            esc(&v.login)
        ));
    }
    for r in &e.pending {
        let name = match r {
            Reviewer::User(login) => login.clone(),
            // A team is named by its slug; it has no login, which is why `still_on_you` cannot match
            // one. Saying so beats a row that looks like nobody is being waited on.
            Reviewer::Team(slug) => format!("team {slug}"),
        };
        who.push_str(&format!(
            "<li><span class=\"dot dot-wait\"></span>{} re-review pending</li>",
            esc(&name)
        ));
    }
    let who = if who.is_empty() { String::new() } else { format!("<ul class=\"who\">{who}</ul>") };

    // The size goes on the title's row, right edge, so a list's sizes line up into one column. A long
    // title wraps beside it. No size, no row: the card stays exactly what it was. Only on the review
    // list, where the size decides when to take a review on; your own pull requests you already know.
    let size = e.changes.filter(|_| axis == PrAxis::ReviewRequested);
    let head = match size {
        Some(c) => format!("<div class=\"hrow\"><h2>{headline}</h2>{}</div>", diff(c)),
        None => format!("<h2>{headline}</h2>"),
    };

    format!("<div class=\"card\">{head}<div class=\"meta\">{meta}</div>{who}{actions}</div>\n")
}

/// "+120 −30 · 4 files": a real minus sign, and thin spaces grouping the thousands.
fn diff(c: Changes) -> String {
    let plural = if c.files == 1 { "" } else { "s" };
    format!(
        "<span class=\"diff\"><span class=\"add\">+{}</span><span class=\"del\">\u{2212}{}</span><span class=\"files\">\u{b7} {} file{plural}</span></span>",
        grouped(c.additions),
        grouped(c.deletions),
        c.files
    )
}

/// `1234567` as "1 234 567", the gaps thin spaces.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{2009}');
        }
        out.push(d);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_789_000_000;

    fn entry(url: &str) -> PrEntry {
        PrEntry {
            id: None,
            url: url.to_string(),
            title: Some("Fix the bed-exit debounce".to_string()),
            repo: Some("qumea/care-api".to_string()),
            number: Some(2204),
            author: Some("octocat".to_string()),
            updated_at: Some("2026-09-15T09:12:33Z".to_string()),
            is_draft: false,
            conflicting: false,
            bot_review: None,
            checks: CheckRollup::Success,
            verdicts: vec![],
            pending: vec![],
            branch: None,
            head_ref: None,
            labels: Vec::new(),
            changes: None,
        }
    }

    /// The one portal every existing install has, as the page sees it.
    static GITHUB: std::sync::LazyLock<PortalInfo> = std::sync::LazyLock::new(|| PortalInfo {
        id: crate::portal::PortalId("github".to_string()),
        kind: crate::portal::PortalKind::GitHub,
        display_name: "GitHub".to_string(),
        link_prefix: "https://github.com/".to_string(),
        inbox_url: "https://github.com/pulls/inbox".to_string(),
        status_page: None,
        capabilities: crate::portal::Capabilities {
            auth_style: crate::portal::AuthStyle::DeviceFlow,
            conflict_state: true,
            rereview_pending: true,
            team_reviewers: true,
            bot_reviewer: Some("Copilot"),
            merged_state: true,
        },
        min_poll_interval: Duration::from_secs(60),
    });

    /// A second portal, so the grouping has something to group.
    static GITLAB: std::sync::LazyLock<PortalInfo> = std::sync::LazyLock::new(|| PortalInfo {
        id: crate::portal::PortalId("gitlab".to_string()),
        display_name: "GitLab".to_string(),
        link_prefix: "https://gitlab.example/".to_string(),
        inbox_url: "https://gitlab.example/dashboard/merge_requests".to_string(),
        ..GITHUB.clone()
    });

    fn group(entries: Option<&[PrEntry]>) -> PortalGroup<'_> {
        PortalGroup { info: &GITHUB, entries }
    }

    fn page(entries: Option<&[PrEntry]>) -> String {
        axis_page(PrAxis::ChangesRequested, &[group(entries)], Some(Duration::from_secs(47)), "deadbeef", NOW, "cafebabe", None)
    }

    // ── Escaping: the security surface ────────────────────────────────────────

    /// Ampersand first, or `&lt;` would come back as `&amp;amp;lt;`.
    #[test]
    fn escaping_covers_every_dangerous_character() {
        assert_eq!(esc("&"), "&amp;");
        assert_eq!(esc("&lt;"), "&amp;lt;");
        assert_eq!(esc("<b>"), "&lt;b&gt;");
        assert_eq!(esc("a \"b\" 'c'"), "a &quot;b&quot; &#39;c&#39;");
        assert_eq!(esc("plain"), "plain");
    }

    /// A PR title is text GitHub hands us from whoever opened the pull request. It reaches a page in
    /// the user's browser, so it is the one input on this page that has to be treated as hostile.
    #[test]
    fn a_title_that_is_an_injection_attempt_is_inert() {
        let mut e = entry("https://github.com/o/r/pull/1");
        e.title = Some(r#""><img src=x onerror=alert(1)>"#.to_string());
        let html = page(Some(&[e]));
        assert!(!html.contains("<img src=x"), "the tag must not survive as markup");
        assert!(html.contains("&lt;img src=x"), "it should be visible as text instead");
    }

    /// Escaping `"` is what stops a title closing an attribute and opening an event handler.
    #[test]
    fn an_attribute_break_out_is_escaped() {
        let mut e = entry("https://github.com/o/r/pull/1");
        e.title = Some(r#"a" onmouseover="evil()"#.to_string());
        let html = page(Some(&[e]));
        assert!(!html.contains(r#"onmouseover="evil()"#));
    }

    /// `esc` cannot save an `href`: `javascript:alert(1)` has not one escapable character in it, and
    /// would survive untouched into a link the user is invited to click. Only GitHub's own https URLs
    /// become links; anything else is rendered as text.
    #[test]
    fn only_github_https_urls_become_links() {
        assert_eq!(safe_url("https://github.com/o/r/pull/1", &GITHUB.link_prefix), Some("https://github.com/o/r/pull/1"));
        for hostile in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "http://github.com/o/r/pull/1",
            "https://evil.com/",
            "https://github.com.evil.com/",
            "",
        ] {
            assert_eq!(safe_url(hostile, &GITHUB.link_prefix), None, "{hostile} must not become a link");
        }
    }

    #[test]
    fn a_rejected_url_renders_as_text_not_a_link() {
        let mut e = entry("javascript:alert(1)");
        e.title = Some("Sneaky".to_string());
        let html = page(Some(&[e]));
        assert!(!html.contains("href=\"javascript:"));
        assert!(!html.contains("href=\"j"));
    }

    /// **Exactly one script, and it is ours.**
    ///
    /// The page ran nothing at all until the live refresh arrived. It now runs one small script, so
    /// the rule changed from "none" to "one, named by nonce" — and that is the property worth
    /// holding: a second `<script>` appearing here would be one nobody wrote on purpose, and the CSP
    /// would refuse it anyway for want of the nonce.
    #[test]
    fn exactly_one_script_is_emitted_and_it_carries_the_nonce() {
        for entries in [None, Some(&[][..]), Some(&[entry("https://github.com/o/r/pull/1")][..])] {
            let html = page(entries);
            assert_eq!(html.matches("<script").count(), 1, "got {html}");
            assert_eq!(html.matches(r#"<script nonce="cafebabe">"#).count(), 1);
        }
    }

    /// And hostile content still cannot become one. Escaping is the rule; the nonce is the backstop.
    #[test]
    fn a_title_cannot_introduce_a_script() {
        let mut e = entry("https://github.com/o/r/pull/1");
        e.title = Some("</script><script>alert(1)</script>".to_string());
        let html = page(Some(&[e]));
        assert_eq!(html.matches("<script").count(), 1, "only ours survives");
        assert!(html.contains("&lt;/script&gt;"));
    }

    /// Without this the first click through to github.com hands GitHub the page's own URL, token and
    /// all, in the `Referer` header.
    /// The footer used to offer "the same query on GitHub", built from the axis's own search string.
    /// It was not the same query — two of the three bars narrow their hits client-side, so no search
    /// page can match them — and the URL did not work either. The inbox is honest and always does.
    #[test]
    fn every_outbound_link_goes_to_the_pr_inbox() {
        for entries in [None, Some(&[][..])] {
            let html = page(entries);
            assert!(html.contains(&GITHUB.inbox_url), "got {html}");
            assert!(!html.contains("github.com/pulls?q="), "no hand-built search URL: {html}");
            assert!(!html.contains("same query"), "and no claim to be one: {html}");
        }
    }

    #[test]
    fn every_outbound_link_is_noreferrer() {
        let html = page(Some(&[entry("https://github.com/o/r/pull/1")]));
        // Outbound only: a link back into GitHoot, like the settings gear, leaves nothing to leak.
        let links = html.matches("<a ").count() - html.matches("<a class=\"cog\" href=\"/").count();
        assert!(links > 0, "the page should link somewhere");
        assert_eq!(html.matches("noreferrer").count(), links, "every link, not most of them");
    }

    /// Links replace the page rather than piling up tabs. Opening a new tab per click is the habit
    /// this whole page was built to get away from, and the back button is the way back to the list.
    #[test]
    fn no_link_opens_a_new_tab() {
        for entries in [None, Some(&[][..]), Some(&[entry("https://github.com/o/r/pull/1")][..])] {
            let html = page(entries);
            assert!(!html.contains("target="), "got: {html}");
        }
    }

    // ── What the page says ────────────────────────────────────────────────────

    /// `None` is "we do not know", and it must never be dressed up as a zero. Same refusal
    /// `PollState::pr_menu_label` makes about showing a count it no longer stands behind.
    #[test]
    fn an_unconfirmed_list_says_so_and_never_shows_a_zero() {
        let html = page(None);
        assert!(html.contains("not known") || html.contains("no confirmed list"), "got: {html}");
        assert!(!html.contains(">0<"), "an unknown list is not an empty one");
    }

    #[test]
    fn a_confirmed_empty_list_reads_as_nothing_here() {
        let html = page(Some(&[]));
        assert!(html.to_lowercase().contains("nothing"));
    }

    /// GitHub's search answers in "best match" relevance order when the query names no sort, which
    /// for these three queries is effectively arbitrary — the same poll twice can hand back the same
    /// pull requests in a different order. A list you are meant to scan has to sit still.
    #[test]
    fn the_list_is_newest_first_whatever_order_github_sent() {
        let at = |n: u64, iso: &str| {
            let mut e = entry(&format!("https://github.com/o/r/pull/{n}"));
            e.number = Some(n);
            e.updated_at = Some(iso.to_string());
            e
        };
        let scrambled = [
            at(2, "2026-09-10T00:00:00Z"),
            at(3, "2026-09-01T00:00:00Z"),
            at(1, "2026-09-14T00:00:00Z"),
        ];
        let html = page(Some(&scrambled));
        // The full span text, not "#1": the stylesheet is full of hex colours like `#1c1f23`.
        let seen: Vec<_> = [1, 2, 3]
            .map(|n| {
                let needle = format!("<span>qumea/care-api #{n}</span>");
                html.find(&needle).unwrap_or_else(|| panic!("missing {needle} in {html}"))
            })
            .into_iter()
            .collect();
        assert!(seen[0] < seen[1] && seen[1] < seen[2], "newest first, got {seen:?}");
    }

    /// An entry GitHub gave no `updatedAt` cannot be placed by date. It goes last rather than
    /// sorting as the epoch and displacing something real from the top of the list.
    #[test]
    fn an_entry_without_a_date_sorts_last_rather_than_oldest() {
        let mut undated = entry("https://github.com/o/r/pull/9");
        undated.number = Some(9);
        undated.updated_at = None;
        let mut old = entry("https://github.com/o/r/pull/8");
        old.number = Some(8);
        old.updated_at = Some("2020-01-01T00:00:00Z".to_string());
        let html = page(Some(&[undated, old]));
        let at = |n: u32| html.find(&format!("<span>qumea/care-api #{n}</span>")).expect("a card");
        assert!(at(8) < at(9), "the dated one comes first");
    }

    #[test]
    fn each_pr_shows_repo_number_author_and_age() {
        let html = page(Some(&[entry("https://github.com/o/r/pull/1")]));
        assert!(html.contains("qumea/care-api"));
        assert!(html.contains("#2204"));
        assert!(html.contains("octocat"));
        assert!(html.contains("Fix the bed-exit debounce"));
    }

    /// Copilot never approves and never requests changes, so a pull request can be on the
    /// work-required page for a reason with no verdict behind it. Saying so is what keeps the page
    /// from listing a PR it cannot explain.
    #[test]
    fn unresolved_copilot_comments_are_named_on_the_card() {
        let mut e = entry("https://github.com/o/r/pull/1");
        e.bot_review = Some(crate::portal::types::BotReview { name: "Copilot".into(), unresolved: 3 });
        let html = page(Some(&[e]));
        assert!(html.contains("3 unresolved Copilot comments"), "got: {html}");
    }

    /// Singular, because "1 unresolved Copilot comments" is the kind of thing people notice.
    #[test]
    fn one_copilot_comment_reads_as_one() {
        let mut e = entry("https://github.com/o/r/pull/1");
        e.bot_review = Some(crate::portal::types::BotReview { name: "Copilot".into(), unresolved: 1 });
        assert!(page(Some(&[e])).contains("1 unresolved Copilot comment<"));
    }

    /// The review list, the only one that shows a change's size.
    fn review_page(entries: Option<&[PrEntry]>) -> String {
        axis_page(PrAxis::ReviewRequested, &[group(entries)], Some(Duration::from_secs(47)), "deadbeef", NOW, "cafebabe", None)
    }

    /// How big a review is decides when to take it on, so the size sits on the title's row, right
    /// edge, where the sizes of a whole list line up into one column to scan.
    #[test]
    fn the_size_of_the_change_sits_beside_the_title() {
        let mut e = entry("https://github.com/o/r/pull/1");
        e.changes = Some(crate::portal::types::Changes { additions: 120, deletions: 30, files: 4 });
        let html = review_page(Some(&[e]));
        assert!(
            html.contains(concat!(
                r#"<div class="hrow"><h2><a href="https://github.com/o/r/pull/1" rel="noreferrer">Fix the bed-exit debounce</a></h2>"#,
                r#"<span class="diff"><span class="add">+120</span><span class="del">"#,
                "\u{2212}30",
                r#"</span><span class="files">"#,
                "\u{b7} 4 files</span></span></div>",
            )),
            "got: {html}"
        );
    }

    /// A thin space groups the thousands, so "+1840" and "+184" do not read alike at a glance.
    #[test]
    fn a_large_change_groups_its_thousands() {
        let mut e = entry("https://github.com/o/r/pull/1");
        e.changes = Some(crate::portal::types::Changes { additions: 1840, deletions: 1_234_567, files: 37 });
        let html = review_page(Some(&[e]));
        assert!(html.contains("+1\u{2009}840<"), "got: {html}");
        assert!(html.contains("\u{2212}1\u{2009}234\u{2009}567<"), "got: {html}");
    }

    #[test]
    fn one_file_reads_as_one_and_an_unknown_size_says_nothing() {
        let mut e = entry("https://github.com/o/r/pull/1");
        e.changes = Some(crate::portal::types::Changes { additions: 1, deletions: 0, files: 1 });
        assert!(review_page(Some(&[e])).contains("\u{b7} 1 file<"));
        let html = review_page(Some(&[entry("https://github.com/o/r/pull/1")]));
        assert!(!html.contains("class=\"diff\""));
        assert!(html.contains("<div class=\"card\"><h2>"), "no size, no row to lay it out in");
    }

    /// Only the review list: the size decides when to take a review on, while on your own pull requests
    /// it is something you already know and the card has no use for.
    #[test]
    fn only_the_review_list_shows_the_size() {
        let mut e = entry("https://github.com/o/r/pull/1");
        e.changes = Some(crate::portal::types::Changes { additions: 120, deletions: 30, files: 4 });
        let list = [e];
        for axis in [PrAxis::ReadyToMerge, PrAxis::ChangesRequested] {
            let html = axis_page(axis, &[group(Some(&list))], None, "deadbeef", NOW, "cafebabe", None);
            assert!(!html.contains("class=\"diff\""), "{axis:?}: {html}");
            assert!(!items_json(axis, &[group(Some(&list))], None, NOW, None).contains("class=\\\"diff\\\""), "{axis:?} fragment");
        }
        assert!(items_json(PrAxis::ReviewRequested, &[group(Some(&list))], None, NOW, None).contains("class=\\\"diff\\\""), "review fragment");
    }

    #[test]
    fn no_copilot_comments_says_nothing() {
        assert!(!page(Some(&[entry("https://github.com/o/r/pull/1")])).contains("Copilot"));
    }

    /// The settings page's section headings are small uppercase labels. That style was added as a
    /// bare `h2` rule, and a PR title is also an `h2` — so every title on the PR pages rendered in
    /// capitals, from 2.0.0 to 2.0.3. The rule is class-scoped now, and this pins the selectors: the
    /// section headings, and onboarding's "Step 1 of 2" label.
    #[test]
    fn only_settings_section_headings_are_uppercased() {
        let uppercased: Vec<&str> = STYLESHEET
            .split('}')
            .filter(|rule| rule.contains("text-transform:uppercase"))
            .map(|rule| rule.split('{').next().unwrap_or("").trim())
            .collect();
        assert!(uppercased.is_empty(), "no tracked capitals anywhere, got {uppercased:?}");

        let html = page(Some(&[entry("https://github.com/o/r/pull/1")]));
        assert!(html.contains("<h2><a "), "a PR title is a plain h2 with a link in it");
        assert!(!html.contains("class=\"section\""), "and the PR page has no section headings");
    }

    #[test]
    fn a_draft_is_marked() {
        let mut e = entry("https://github.com/o/r/pull/1");
        e.is_draft = true;
        assert!(page(Some(&[e])).contains("Draft"));
    }

    /// A null rollup means "no checks configured" just as often as it means "could not read it", and
    /// neither is a failure. Painting it red would invent a problem the user then goes looking for.
    #[test]
    fn an_unknown_check_rollup_is_not_shown_as_failing() {
        let mut e = entry("https://github.com/o/r/pull/1");
        e.checks = CheckRollup::Unknown;
        let html = page(Some(&[e]));
        // The pill on the card, not the stylesheet, which of course defines every class.
        assert!(html.contains(r#"<span class="pill checks-unknown">"#));
        assert!(!html.contains(r#"<span class="pill checks-failure">"#));
    }

    #[test]
    fn reviewer_verdicts_are_named() {
        let mut e = entry("https://github.com/o/r/pull/1");
        e.verdicts = vec![
            crate::portal::types::Verdict { login: "alice".into(), state: ReviewState::Approved },
            crate::portal::types::Verdict { login: "bob".into(), state: ReviewState::ChangesRequested },
        ];
        e.pending = vec![Reviewer::User("carol".into()), Reviewer::Team("backend".into())];
        let html = page(Some(&[e]));
        for who in ["alice", "bob", "carol", "backend"] {
            assert!(html.contains(who), "{who} should be named");
        }
    }

    /// The accent is the tray's own colour, read from `icons`, so the page you land on is
    /// recognisable as the bar you clicked.
    #[test]
    fn the_page_carries_the_axis_colour_the_icon_draws() {
        for (axis, color) in [
            (PrAxis::ReviewRequested, icons::REVIEW_DOT_COLOR),
            (PrAxis::ReadyToMerge, icons::MERGE_DOT_COLOR),
            (PrAxis::ChangesRequested, icons::CHANGES_DOT_COLOR),
        ] {
            let html = axis_page(axis, &[group(Some(&[]))], None, "tok", NOW, "n", None);
            assert!(html.contains(&icons::css_hex(color)), "{axis:?} should wear its own colour");
        }
    }

    /// Three pages, three headings, and no page wearing another bar's words — the page you land on
    /// has to be the bar you clicked.
    /// The sheet must not carry an `--accent` of its own. It used to, as a grey default written
    /// *before* the axis colour, so later-wins painted every page grey while the colour test above
    /// still passed — the right hex was in the string, just overridden.
    #[test]
    fn the_axis_accent_is_the_only_definition_and_comes_last() {
        assert!(!STYLESHEET.contains("--accent:"), "the sheet must not define the accent");
        let html = axis_page(PrAxis::ReadyToMerge, &[group(Some(&[]))], None, "t", NOW, "n", None);
        let hex = icons::css_hex(icons::MERGE_DOT_COLOR);
        assert_eq!(html.matches("--accent:").count(), 1, "exactly one definition");
        let accent_at = html.find(&format!("--accent:{hex}")).expect("the axis colour");
        let sheet_at = html.find("--bg:").expect("the sheet");
        assert!(accent_at > sheet_at, "the accent has to win, so it has to come last");
    }

    /// Every list carries a gear in its header, the last thing in it, linking to the settings.
    #[test]
    fn every_list_links_to_the_settings_from_its_header() {
        for axis in PrAxis::ALL {
            let html = axis_page(axis, &[group(Some(&[]))], None, "tok", NOW, "n", None);
            let header = &html[html.find("<header>").unwrap()..html.find("</header>").unwrap()];
            let link = format!("<a class=\"cog\" href=\"/tok/general\" aria-label=\"Settings\" title=\"Settings\">{}</a>", crate::ui::GEAR);
            assert!(header.ends_with(&link), "{axis:?}: {header}");
        }
    }

    #[test]
    fn every_axis_renders_and_names_only_itself() {
        for axis in PrAxis::ALL {
            let html = axis_page(axis, &[group(Some(&[]))], None, "tok", NOW, "n", None);
            assert!(html.contains(heading(axis)), "{axis:?} should name itself");
            for other in PrAxis::ALL.into_iter().filter(|o| *o != axis) {
                assert!(!html.contains(heading(other)), "{axis:?} must not name {other:?}");
            }
        }
    }

    #[test]
    fn the_page_declares_utf8_and_a_language() {
        let html = page(Some(&[]));
        assert!(html.contains(r#"<meta charset="utf-8">"#));
        assert!(html.contains(r#"<html lang="en">"#));
    }

    /// The owl is served, not inlined, so the CSP can stay at `img-src 'self'`.
    #[test]
    fn the_logo_is_fetched_from_our_own_token_path() {
        assert!(page(Some(&[])).contains(r#"src="/deadbeef/owl.png""#));
    }

    /// Every page signs off with the owl and where GitHoot lives, so a page found in a tab days later
    /// says what made it. The PR page's footer already names GitHoot, so the name is the link there,
    /// and a second line saying it again would be clutter.
    #[test]
    fn the_pr_page_footer_links_githoot_with_the_owl_before_it() {
        let html = page(Some(&[]));
        assert!(html.contains(concat!(
            r#"<footer>Rendered locally by <a class="owl-link" href="https://github.com/HerrDerb/githoot" rel="noreferrer">"#,
            r#"<img src="/deadbeef/owl.png" alt="" width="14" height="14">GitHoot</a> from its last poll"#,
        )), "got: {html}");
        assert!(!html.contains(r#"class="brand""#), "no second line saying it again: {html}");
        assert!(html.ends_with("</script>\n</main>\n</body>\n</html>\n"), "got: {html}");
    }

    /// The same owl link as the PR page's footer, in a footer of its own: one line, one style.
    #[test]
    fn the_settings_unavailable_page_ends_with_the_owl_too() {
        assert!(settings_unavailable("deadbeef").ends_with(concat!(
            r#"<footer><a class="owl-link" href="https://github.com/HerrDerb/githoot" rel="noreferrer">"#,
            r#"<img src="/deadbeef/owl.png" alt="" width="14" height="14">GitHoot</a></footer>"#,
            "\n</main>\n</body>\n</html>\n",
        )));
    }

    // ── Live refresh ──────────────────────────────────────────────────────────

    fn live(entries: Option<&[PrEntry]>) -> String {
        items_json(PrAxis::ChangesRequested, &[group(entries)], Some(Duration::from_secs(47)), NOW, None)
    }

    /// The fragment must render the *same* cards the page does, or a refresh would quietly swap the
    /// list for a second renderer's idea of it. One function, used by both.
    #[test]
    fn the_fragment_renders_exactly_what_the_page_does() {
        let e = entry("https://github.com/o/r/pull/1");
        let page_html = page(Some(std::slice::from_ref(&e)));
        let fragment = live(Some(&[e]));
        let items = fragment
            .split(r#""items":"#)
            .nth(1)
            .expect("an items field")
            .trim_end_matches('}');
        // The JSON string is escaped; the card markup still has to be in the page verbatim.
        let unescaped = items.trim_matches('"').replace("\\\"", "\"").replace("\\n", "\n");
        assert!(page_html.contains(&unescaped), "fragment:\n{unescaped}\n\npage:\n{page_html}");
    }

    /// Three fields, on purpose. The **age is a number of seconds, never a rendered string** — that
    /// is what lets the page tick it locally and the server answer `304` while it does.
    #[test]
    fn the_fragment_sends_an_age_a_count_and_the_items() {
        let json = live(Some(&[entry("https://github.com/o/r/pull/1")]));
        assert!(json.contains(r#""age":47"#), "got {json}");
        assert!(json.contains(r#""count":"1 pull request(s) · ""#), "got {json}");
        assert!(json.contains(r#""items":"#), "got {json}");
        assert!(json.starts_with('{') && json.ends_with('}'));
    }

    /// Nothing in the payload may carry a rendered age, or it would change every second and no
    /// response could ever be unchanged — which is the whole premise of the conditional request.
    #[test]
    fn nothing_in_the_fragment_carries_a_rendered_age() {
        let json = live(Some(&[entry("https://github.com/o/r/pull/1")]));
        assert!(!json.contains("as of"), "got {json}");
        assert!(!json.contains("ago"), "got {json}");
    }

    /// A poll that never happened says so with a null rather than a zero age.
    #[test]
    fn an_unpolled_fragment_sends_a_null_age() {
        let json = items_json(PrAxis::ChangesRequested, &[group(None)], None, NOW, None);
        assert!(json.contains(r#""age":null"#), "got {json}");
    }

    #[test]
    fn the_page_wires_up_the_live_region_and_the_script() {
        let html = page(Some(&[entry("https://github.com/o/r/pull/1")]));
        assert!(html.contains(r#"id="asof""#));
        assert!(html.contains(r#"id="items""#));
        assert!(html.contains(r#"nonce="cafebabe""#), "the script must carry its CSP nonce");
        assert!(html.contains("/items"), "it has to know where to fetch from");
    }

    // ── Mutes on the PR page ──────────────────────────────────────────────────

    fn bar_page(until: &dyn Fn(&str) -> Option<u64>) -> String {
        let a = PrEntry { id: Some("PR_a".into()), title: Some("Alpha".into()), ..entry("https://github.com/o/r/pull/1") };
        let b = PrEntry { id: Some("PR_b".into()), title: Some("Bravo".into()), ..entry("https://github.com/o/r/pull/2") };
        let m = Mutes { token: "tok", axis: PrAxis::ChangesRequested, now_unix: NOW, until };
        let list = [a, b];
        axis_page(PrAxis::ChangesRequested, &[group(Some(&list))], None, "tok", NOW, "n", Some(&m))
    }

    /// Every active row offers the three durations, as posts back to this axis.
    #[test]
    fn each_row_offers_three_mute_durations() {
        let html = bar_page(&|_| None);
        for days in [3, 7, 30] {
            assert!(html.contains(&format!(r#"name="days" value="{days}"><button class="link" type="submit">{days} days</button>"#)), "{days}");
        }
        assert!(html.contains(r#"action="/tok/work-required/mute""#));
        assert!(!html.contains("muted-head\">Muted"), "nothing muted, no section");
    }

    /// A muted pull request moves under "Muted" at the bottom, says how long is left, offers
    /// Unmute, and drops out of the count.
    #[test]
    fn a_muted_row_sits_below_a_muted_heading_and_offers_unmute() {
        let html = bar_page(&|k| (k == "PR_a").then_some(NOW + 5 * 86_400));
        let head = html.find("muted-head\">Muted").expect("a muted section");
        let alpha = html.find("Alpha").unwrap();
        let bravo = html.find("Bravo").unwrap();
        assert!(bravo < head && head < alpha, "active first, muted after the heading");
        assert!(html.contains("Muted, back in 5 days"));
        assert!(html.contains(r#"<a href="/tok/muted">all muted</a>"#), "a way to every muted PR");
        assert!(html.contains(r#"value="0"><button class="link" type="submit">Unmute</button>"#));
        assert!(html.contains("1 pull request(s)"), "the muted one is not counted");
    }

    /// Filled buttons are ink on the page colour, never the accent: the bright accents are about
    /// 2:1 against white. Ink and its inverse are the page's own text pair, so they always read.
    #[test]
    fn filled_buttons_are_ink_not_accent() {
        assert!(STYLESHEET.contains("button{background:var(--ink);color:var(--on-ink)"), "the button fill");
        assert!(STYLESHEET.contains("a.button{display:inline-block;background:var(--ink);color:var(--on-ink)"), "the link button");
        assert!(!STYLESHEET.contains("color-mix(in srgb,var(--accent) 60%,#000)"), "no darkened accent fills left");
    }

    /// `hidden` must win over any `display` a class sets, or a card shows its idle buttons and its
    /// sign-in panel at once: `.actions{display:flex}` outranks the browser's own `[hidden]` rule.
    #[test]
    fn the_hidden_attribute_always_hides() {
        assert!(STYLESHEET.contains("[hidden]{display:none!important}"));
    }

    /// The client card's tools are tinted tags, not outlined chips: a grey outline all but vanishes on
    /// a dark card. The tint is mixed from the theme's own green and red, so both themes get one.
    #[test]
    fn the_client_cards_tags_are_tinted_from_the_themes_own_colours() {
        assert!(STYLESHEET.contains(".client-card .head{display:flex;align-items:center"), "on the name's line");
        assert!(STYLESHEET.contains(".tag-ok{background:color-mix(in srgb,var(--ok) 18%,transparent);color:var(--ok)}"));
        assert!(STYLESHEET.contains(".tag-no{background:color-mix(in srgb,var(--bad) 18%,transparent);color:var(--bad)}"));
    }

    /// Experimental settings are marked by the stylesheet alone, picked by their input: the cleanup
    /// checkbox and the Orca option. The names it picks must be the real ones, or the pill vanishes.
    #[test]
    fn the_experimental_pill_is_drawn_by_the_stylesheet_for_its_inputs() {
        let cleanup = format!("label:has(>input[name={}])::after", crate::agents::sweep::KEY);
        let orca = "label:has(>input[name=agentsClient][value=orca])::after";
        assert!(STYLESHEET.contains(&cleanup), "{cleanup}");
        assert!(STYLESHEET.contains(orca), "{orca}");
        assert!(STYLESHEET.contains("content:'Experimental'"));
        assert!(crate::agents::clients::CHOICES.iter().any(|(v, _)| *v == "orca"), "the option it picks exists");
        let desktop = "label:has(>input[name=agentsClient][value=claude-desktop])::after";
        assert!(STYLESHEET.contains(desktop), "{desktop}");
        assert!(crate::agents::clients::CHOICES.iter().any(|(v, _)| *v == "claude-desktop"), "the option it picks exists");
        assert!(crate::agents::dispatch::SETTINGS.iter().any(|s| s.key == "agentsClient"), "the radio it picks exists");
    }

    /// Every link a page renders is caught by a rule that names its container: `.card a`,
    /// `footer a`, `.empty a`, `.tabs a`. A link in a `.section` heading was caught by none of
    /// them, so "all muted" took the browser's own `#0000EE`, underlined and purple once visited,
    /// glued to dim grey uppercase text. Against the dark sheet's `--bg` that is about 1.3:1,
    /// which is not a link so much as a rumour of one.
    ///
    /// The sheet styles by container and never by bare element, and that is not taste: a bare
    /// `h2` rule is what put every PR title in capitals from 2.0.0 to 2.0.3, which
    /// `only_settings_section_headings_are_uppercased` now pins. A bare `a` rule would not
    /// actually reach a card title — `.card a` outranks it — but it would silently decide the
    /// look of every link added after it, which is the same trap one specificity notch further
    /// along. So links stay opt-in by container, and this pins that too.
    #[test]
    fn the_muted_heading_link_is_coloured_by_the_sheet_not_the_browser() {
        let html = bar_page(&|k| (k == "PR_a").then_some(NOW + 5 * 86_400));
        assert!(html.contains(r#"<a href="/tok/muted">all muted</a>"#), "the link this is about");

        // A selector "colours a link" when it names an anchor and sets a colour on it.
        let colours = |wanted: &str| {
            STYLESHEET.split('}').any(|rule| {
                let (selector, body) = rule.split_once('{').unwrap_or(("", ""));
                selector.split(',').any(|s| s.trim() == wanted) && body.contains("color:")
            })
        };
        assert!(!colours("a"), "link colour is opt-in by container, never by bare element");
        assert!(colours(".section a"), "so the heading link needs a rule of its own");
    }

    /// Everything muted still says "Nothing here", with the muted section below it.
    #[test]
    fn a_bar_with_only_muted_prs_says_nothing_needs_you() {
        let html = bar_page(&|_| Some(NOW + 3 * 86_400));
        assert!(html.contains("Nothing here right now."));
        assert!(html.find("Nothing here").unwrap() < html.find("muted-head\">Muted").unwrap());
    }

    /// The page posts its mute links back to itself, so it must not null its own `Origin`.
    #[test]
    fn the_pr_page_keeps_an_origin_for_its_mute_links() {
        let html = bar_page(&|_| None);
        assert!(html.contains(r#"<meta name="referrer" content="same-origin">"#));
        assert!(!html.contains("no-referrer\""), "the document policy must not be no-referrer");
        assert!(html.contains(r#"rel="noreferrer""#), "outbound links still send nothing");
    }

    // ── Age ───────────────────────────────────────────────────────────────────

    #[test]
    fn an_iso_timestamp_becomes_a_relative_age() {
        const T: u64 = 1_789_463_553; // 2026-09-15T09:12:33Z
        let t = "2026-09-15T09:12:33Z";
        assert_eq!(age(t, T), "just now");
        assert_eq!(age(t, T + 90), "1 m");
        assert_eq!(age(t, T + 3 * 3600), "3 h");
        assert_eq!(age(t, T + 6 * 86_400), "6 d");
    }

    /// Never a panic and never a lie: an unreadable timestamp shows what GitHub actually said.
    #[test]
    fn an_unparseable_timestamp_falls_back_to_the_raw_text() {
        assert_eq!(age("not a date", NOW), "not a date");
        assert_eq!(age("", NOW), "");
    }

    #[test]
    fn a_leap_day_parses() {
        assert_eq!(age("2024-02-29T00:00:00Z", 1_709_164_800), "just now");
    }

    /// A clock a few seconds behind GitHub's must not render a negative age.
    #[test]
    fn a_future_timestamp_reads_as_just_now() {
        assert_eq!(age("2026-09-15T09:12:33Z", 1_789_463_553 - 500), "just now");
    }

    // ─── Golden markup ───────────────────────────────────────────────────────
    //
    // The refresh payload for one fully decorated card and for both empty states, verbatim. Same
    // purpose as `state`'s golden wording: the portal refactor promises a GitHub-only user sees no
    // difference, and the page is where most of the GitHub-shaped output lives.

    #[test]
    fn golden_items_json_for_a_decorated_card() {
        let mut e = entry("https://github.com/qumea/care-api/pull/2204");
        e.is_draft = true;
        e.conflicting = true;
        e.bot_review = Some(crate::portal::types::BotReview { name: "Copilot".into(), unresolved: 2 });
        e.checks = CheckRollup::Failure;
        e.verdicts = vec![
            crate::portal::types::Verdict { login: "alice".into(), state: ReviewState::Approved },
            crate::portal::types::Verdict { login: "bob".into(), state: ReviewState::ChangesRequested },
        ];
        e.pending = vec![Reviewer::User("carol".into()), Reviewer::Team("platform".into())];
        let json = items_json(PrAxis::ChangesRequested, &[group(Some(&[e]))], Some(Duration::from_secs(47)), NOW, None);
        assert_eq!(json, r#"{"age":47,"count":"1 pull request(s) · ","items":"<div class=\"card\"><h2><a href=\"https://github.com/qumea/care-api/pull/2204\" rel=\"noreferrer\">Fix the bed-exit debounce</a></h2><div class=\"meta\"><span>qumea/care-api #2204</span><span>octocat</span><span>updated just now</span><span class=\"pill draft\">Draft</span><span class=\"pill checks-failure\">Merge conflict</span><span class=\"pill checks-pending\">2 unresolved Copilot comments</span><span class=\"pill checks-failure\">Checks failing</span></div><ul class=\"who\"><li><span class=\"dot dot-ok\"></span>alice approved</li><li><span class=\"dot dot-no\"></span>bob requested changes</li><li><span class=\"dot dot-wait\"></span>carol re-review pending</li><li><span class=\"dot dot-wait\"></span>team platform re-review pending</li></ul></div>\n"}"#);
    }

    #[test]
    fn golden_items_json_for_both_empty_states() {
        assert_eq!(items_json(PrAxis::ChangesRequested, &[group(None)], None, NOW, None), r#"{"age":null,"count":"","items":"<div class=\"empty\"><p>This list is <strong>not known</strong> right now — GitHoot has no answer it still stands behind for this bar.</p><p><a href=\"https://github.com/pulls/inbox\" rel=\"noreferrer\">Open your pull requests on GitHub</a></p></div>\n"}"#);
        assert_eq!(items_json(PrAxis::ChangesRequested, &[group(Some(&[]))], Some(Duration::from_secs(5)), NOW, None), r#"{"age":5,"count":"0 pull request(s) · ","items":"<div class=\"empty\"><p>Nothing here right now.</p><p><a href=\"https://github.com/pulls/inbox\" rel=\"noreferrer\">Open your pull requests on GitHub</a></p></div>\n"}"#);
    }

    #[test]
    fn golden_unsafe_url_is_text_not_link() {
        let mut e = entry("https://github.com.evil.com/x");
        e.title = Some("t".into());
        let json = items_json(PrAxis::ChangesRequested, &[group(Some(&[e]))], None, NOW, None);
        assert_eq!(json, r#"{"age":null,"count":"1 pull request(s) · ","items":"<div class=\"card\"><h2>t</h2><div class=\"meta\"><span>qumea/care-api #2204</span><span>octocat</span><span>updated just now</span><span class=\"pill checks-success\">Checks passing</span></div></div>\n"}"#);
    }

    // ── Several portals ───────────────────────────────────────────────────────

    /// Two portals, two headings, and each group's own empty state and inbox: "nothing here" on one
    /// says nothing about the other. One portal keeps the old bare markup, which the goldens above
    /// pin down.
    #[test]
    fn several_portals_render_a_heading_and_an_empty_state_each() {
        let a = entry("https://github.com/o/r/pull/1");
        let groups = [
            PortalGroup { info: &GITHUB, entries: Some(&[a]) },
            PortalGroup { info: &GITLAB, entries: Some(&[]) },
        ];
        let html = axis_page(PrAxis::ReviewRequested, &groups, None, "tok", NOW, "n", None);
        assert!(html.contains("<h2 class=\"portal\">GitHub</h2>"), "got {html}");
        assert!(html.contains("<h2 class=\"portal\">GitLab</h2>"));
        assert!(html.contains("Open your pull requests on GitLab"), "GitLab's empty state names GitLab");
        assert!(html.contains(&GITLAB.inbox_url), "and links GitLab's inbox");
        assert!(html.contains("Your pull requests on GitHub") && html.contains("Your pull requests on GitLab"), "footer offers both inboxes");
        assert!(html.contains("1 pull request(s)"), "the count is the sum of confirmed lists");

        let one = page(Some(&[]));
        assert!(!one.contains("class=\"portal\""), "one portal gets no heading");
    }

    /// Which prefix makes a URL clickable is the group's, not a global: the same GitLab URL is a
    /// link under GitLab and text under GitHub, and no group's prefix admits the other's hosts.
    #[test]
    fn the_groups_link_prefix_decides_what_becomes_a_link() {
        let mut mr = entry("https://gitlab.example/g/p/-/merge_requests/7");
        mr.title = Some("Widen the door".to_string());
        let under_gitlab = items_json(PrAxis::ChangesRequested, &[PortalGroup { info: &GITLAB, entries: Some(std::slice::from_ref(&mr)) }], None, NOW, None);
        assert!(under_gitlab.contains("<a href=\\\"https://gitlab.example/g/p/-/merge_requests/7\\\""), "got {under_gitlab}");
        let under_github = items_json(PrAxis::ChangesRequested, &[PortalGroup { info: &GITHUB, entries: Some(std::slice::from_ref(&mr)) }], None, NOW, None);
        assert!(!under_github.contains("href=\\\"https://gitlab.example"), "got {under_github}");
        assert!(under_github.contains("Widen the door"), "shown as text, not hidden");
    }

    /// Before the poll loop has published anything there are no groups at all. That is the "not
    /// known" state with nowhere to send anyone, and it must not claim a count.
    #[test]
    fn no_groups_at_all_is_not_known_with_no_link() {
        let json = items_json(PrAxis::ChangesRequested, &[], None, NOW, None);
        assert!(json.contains("not known"), "got {json}");
        assert!(!json.contains("href"), "no portal, no inbox to offer");
        assert!(json.contains("\"count\":\"\""), "no confirmed list, no number");
    }
}


