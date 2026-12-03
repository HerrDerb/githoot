//! GitHoot's own pages: one small site with a sidebar, organised by what you manage.
//!
//! ```text
//! General        what the tray shows and does: the three bars, the hoot
//! Portals        where pull requests come from   ▸ GitHub
//! Agents         what GitHoot starts for them    which client, which agent, the prompts
//! Muted          pull requests you silenced
//! Updates        this version, Check now, the automatic check
//! Advanced       the local API, log detail
//! ```
//!
//! Portals is the one collection, because `crate::portal` is the one seam: a list page (one card per
//! portal, its state, its main action, ⚙ Settings) and a page per portal. Agents is a page of its
//! own: `crate::agents` is part of GitHoot, and where an agent opens is a setting on it, not a seam.
//!
//! ## Two page shapes, and one rule
//!
//! Every page is a header, then **sections**. A section is a card with its own form and its own Save,
//! drawn from declarations (`crate::setting`), so a Save writes that section and nothing else, and
//! comes back to the same page with one line saying what it did.
//!
//! The rule that used to be enforced by splitting pages apart: **a page that reloads itself shows
//! only the thing that is running.** A sign-in in flight or an update check under way reloads its
//! page until it lands, and while it does, the page shows that and nothing else. No half-filled form
//! can be on screen to lose.
//!
//! The PR pages the tray opens are not part of this site. They are `crate::page`'s, and they link to
//! the muted page, nothing else.

pub mod agents;
pub mod welcome;
pub mod portals;
pub mod updates;

use crate::page::esc;
use crate::setting::{Kind, Setting};
use std::collections::BTreeMap;

/// A page of the site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    General,
    Portals,
    /// A portal by its id. Whether one by that id is configured is the handler's question; the shape
    /// is checked here, so the segment can never be more than a word.
    Portal(String),
    /// The agents GitHoot starts for pull requests, and where they open.
    Agents,
    Muted,
    Updates,
    Advanced,
}

impl Place {
    /// The place a path names, or `None`. Pure, so the router's whole idea of the site is tested
    /// without a socket.
    pub fn parse(leaf: &str, tail: Option<&str>) -> Option<Place> {
        let word = |id: &str| !id.is_empty() && id.len() <= 32 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        Some(match (leaf, tail) {
            ("general", None) => Place::General,
            ("portals", None) => Place::Portals,
            ("portals", Some(id)) if word(id) => Place::Portal(id.to_string()),
            ("agents", None) => Place::Agents,
            ("muted", None) => Place::Muted,
            ("updates", None) => Place::Updates,
            ("advanced", None) => Place::Advanced,
            _ => return None,
        })
    }

    /// The path after the token, as links and redirects use it.
    pub fn path(&self) -> String {
        match self {
            Place::General => "general".to_string(),
            Place::Portals => "portals".to_string(),
            Place::Portal(id) => format!("portals/{id}"),
            Place::Agents => "agents".to_string(),
            Place::Muted => "muted".to_string(),
            Place::Updates => "updates".to_string(),
            Place::Advanced => "advanced".to_string(),
        }
    }

    /// The collection a page sits in, for the sidebar to mark.
    fn parent(&self) -> Option<Place> {
        match self {
            Place::Portal(_) => Some(Place::Portals),
            _ => None,
        }
    }

    /// Whether a POST here is something the page offers. Every page does: each one's forms post back
    /// to it, and the portals list takes Install for a portal that has no page of its own yet.
    pub fn takes_posts(&self) -> bool {
        true
    }
}

/// What the sidebar needs to know that is not fixed: which portals you are signed in to, how many pull
/// requests are muted, and whether a newer release is waiting.
pub struct Site<'a> {
    pub token: &'a str,
    /// This response's script nonce. Empty means no script on the page, and every control still
    /// works by posting its form.
    pub nonce: &'a str,
    /// `(id, display name, signed in)`, in configuration order. The sidebar lists only the portals
    /// you are signed in to; the list page is where the rest are found and signed in to.
    pub portals: Vec<(String, String, bool)>,
    pub muted: usize,
    /// The version a check found, when it is newer than this one.
    pub update: Option<String>,
}

/// The sidebar: every page, collections with their items under them, where you are marked.
///
/// The current page is `aria-current` and highlighted; the collection it sits in is marked too, so a
/// page three clicks deep still says which part of the site it belongs to.
pub fn sidebar(site: &Site, current: &Place) -> String {
    let parent = current.parent();
    let link = |place: Place, label: &str, child: bool| {
        let mut classes = Vec::new();
        if child {
            classes.push("child");
        }
        let here = place == *current;
        if here {
            classes.push("on");
        } else if parent.as_ref() == Some(&place) {
            classes.push("up");
        }
        let class = if classes.is_empty() { String::new() } else { format!(" class=\"{}\"", classes.join(" ")) };
        let aria = if here { " aria-current=\"page\"" } else { "" };
        // An item names its collection for the narrow window, where the sidebar folds into one row of
        // pills and "GitHub" would otherwise read as an equal of "General". Hidden when wide.
        let up = match (&place, child) {
            (Place::Portal(_), true) => "<span class=\"up-name\">Portals › </span>",
            _ => "",
        };
        // The label is already HTML where it carries a badge; every part of it was escaped on the way in.
        format!("<a{class}{aria} href=\"/{}/{}\">{up}{label}</a>", esc(site.token), place.path())
    };
    let mut items = vec![link(Place::General, "General", false), link(Place::Portals, "Portals", false)];
    for (id, name, signed_in) in &site.portals {
        let place = Place::Portal(id.clone());
        // Signed in, or the page you are on: a sidebar that cannot show where you are is lost.
        if *signed_in || place == *current {
            items.push(link(place, &esc(name), true));
        }
    }
    items.push(link(Place::Agents, crate::agents::NAME, false));
    let muted = if site.muted > 0 { format!("Muted ({})", site.muted) } else { "Muted".to_string() };
    items.push(link(Place::Muted, &muted, false));
    let updates = match &site.update {
        Some(version) => format!("Updates <span class=\"badge\">{}</span>", esc(version)),
        None => "Updates".to_string(),
    };
    items.push(link(Place::Updates, &updates, false));
    items.push(link(Place::Advanced, "Advanced", false));
    format!("<nav class=\"side\" aria-label=\"GitHoot settings\">{}</nav>", items.join(""))
}

/// A whole page: the shared head, the sidebar, and `body`.
///
/// `refresh` makes it reload itself to its own plain address every so many seconds. Only a page
/// showing something that is running asks for it; see the module comment.
///
/// The title is a breadcrumb trail from Settings to `title`, the page's own name: every step a link
/// but the last, so a page deep in a collection says where it is and how to get back.
pub fn layout(site: &Site, place: &Place, title: &str, refresh: Option<u32>, body: &str) -> String {
    layout_with_note(site, place, title, refresh, body, "")
}

/// `layout`, with a closing word of the page's own: `note` is HTML, already escaped, said on the
/// footer's one line before the owl.
pub fn layout_with_note(site: &Site, place: &Place, title: &str, refresh: Option<u32>, body: &str, note: &str) -> String {
    let mut trail: Vec<(String, Option<String>)> = vec![("Settings".to_string(), Some(Place::General.path()))];
    if let Some(parent) = place.parent() {
        // Portals is the only collection: every other page stands on its own.
        let label = "Portals";
        debug_assert_eq!(parent, Place::Portals);
        trail.push((label.to_string(), Some(parent.path())));
    }
    trail.push((title.to_string(), None));
    let sep = "<span class=\"sep\" aria-hidden=\"true\">›</span>";
    let crumbs: Vec<String> = trail
        .iter()
        .map(|(label, path)| match path {
            Some(path) => format!("<a href=\"/{}/{path}\">{}</a>", esc(site.token), esc(label)),
            None => format!("<span>{}</span>", esc(label)),
        })
        .collect();
    let heading = format!("<h1 class=\"crumbs\">{}</h1>", crumbs.join(sep));
    let tab: Vec<&str> = trail.iter().map(|(label, _)| label.as_str()).collect();
    let mut h = crate::page::shell_with(
        &tab.join(" › "),
        crate::icons::css_hex(crate::icons::MERGE_DOT_COLOR),
        site.token,
        refresh.map(|secs| (secs, place.path())),
        "site-main",
        Some(&heading),
    );
    // The footer closes the content column, not the page: centred under sidebar and content together it
    // belonged to neither. A sentence, like the PR pages' footer, because the owl alone read as a
    // stray link. "To this machine only" because the listener is loopback-only, behind the token.
    let note = if note.is_empty() { String::new() } else { format!("{note} · ") };
    h.push_str(&format!(
        "<div class=\"site\">{}<div class=\"pane\">\n{body}<footer>{note}Served locally by {}, to this machine \
         only.</footer></div></div>\n",
        sidebar(site, place),
        crate::page::owl_link(site.token)
    ));
    if !site.nonce.is_empty() {
        h.push_str(&format!("<script nonce=\"{}\">{SITE_SCRIPT}</script>\n", esc(site.nonce)));
    }
    h.push_str(crate::page::PAGE_CLOSE);
    h
}

// ── Sections drawn from declarations ─────────────────────────────────────────

/// What every settings page runs, when it has a nonce.
///
/// **Checkboxes and choices save as they change.** A section with no text box is marked
/// `data-autosave`; this hides its Save button and posts the section in the background on every
/// change, asking for a JSON reply, and writes the server's line beside the controls: "Saved." fades
/// after two seconds, a line about a restart stays. Text is still saved on purpose with its button,
/// since half-typed text should not save itself. Without the script every Save button is there and
/// posts as it always did.
///
/// **A "whole or only these" list** (`[data-parts]`) shows its boxes only while "Only these" is chosen.
///
/// **A folder's Browse button** (`[data-browse]`) is revealed here, since it does nothing without the
/// script. It asks GitHoot to show the native folder picker, opened where the box points, and fills the
/// box with the answer. It saves nothing: Save does, as for any text.
///
/// **A login list** (`[data-logins]`) becomes chips with a type-ahead. The comma box stays the one
/// thing the form posts, hidden and kept in step with the chips. From the first letter, a pause in
/// typing asks GitHoot (`action=people`), which asks GitHub: people on your repositories first, then
/// everyone. A stale answer is dropped. Enter, a comma or a space adds what is typed even with no
/// suggestion, Backspace in an empty box takes the last chip off. Nothing saves itself: Save does.
pub(crate) const SITE_SCRIPT: &str = "(function(){\
document.querySelectorAll('form[data-autosave]').forEach(function(f){f.classList.add('auto');});\
/* a pick that asks first, ahead of the autosave: a No puts the radios back as they were, and nothing is saved */\
var was={};document.querySelectorAll('fieldset[data-pick] input:checked').forEach(function(i){was[i.name]=i.value;});\
document.addEventListener('change',function(ev){var t=ev.target;if(!t.closest||!t.closest('fieldset[data-pick]'))return;\
if(t.matches('input[data-confirm]')&&t.checked&&!confirm(t.getAttribute('data-confirm'))){t.checked=false;\
var back=was[t.name]&&t.form.querySelector('input[name=\"'+t.name+'\"][value=\"'+was[t.name]+'\"]');if(back)back.checked=true;\
ev.stopImmediatePropagation();return;}was[t.name]=t.value;},true);\
/* a link to a field, such as a notification's: scrolled to, with the focus in it */\
if(location.hash.indexOf('#field-')===0){var linked=document.getElementById(location.hash.slice(1));\
if(linked){linked.scrollIntoView({block:'center'});var first=linked.querySelector('input');if(first)first.focus();}}\
function times(root){root.querySelectorAll('time[datetime]').forEach(function(t){var d=new Date(t.getAttribute('datetime'));if(!isNaN(d))t.textContent=d.toLocaleString();});}times(document);\
/* a folded card you opened stays open across a reload, such as a button's, for this tab */\
function shelf(id){return 'open:'+location.pathname+':'+id;}\
function remembered(root){root.querySelectorAll('details.fold[id]').forEach(function(d){try{if(sessionStorage.getItem(shelf(d.id))==='1')d.open=true;}catch(e){}});}\
remembered(document);\
document.addEventListener('toggle',function(ev){var d=ev.target;if(!d.matches||!d.matches('details.fold[id]'))return;\
try{if(d.open)sessionStorage.setItem(shelf(d.id),'1');else sessionStorage.removeItem(shelf(d.id));}catch(e){}},true);\
/* cards that keep up by themselves: swapped in place, each left open or shut as it was */\
var live=document.querySelector('[data-live]');if(live){var last=null;setInterval(function(){if(document.hidden)return;\
fetch(live.getAttribute('data-live')).then(function(r){return r.ok?r.text():null;}).then(function(h){if(h===null||h===last)return;last=h;\
var open={};live.querySelectorAll('details[id]').forEach(function(d){open[d.id]=d.open;});live.innerHTML=h;\
live.querySelectorAll('details[id]').forEach(function(d){if(open[d.id])d.open=true;});times(live);}).catch(function(){});},5000);}\
function parts(){document.querySelectorAll('[data-parts]').forEach(function(p){var some=p.querySelector('input[value=\"some\"]');\
var boxes=p.querySelector('.boxes');if(some&&boxes)boxes.hidden=!some.checked;});}parts();\
function shown(){document.querySelectorAll('[data-shown-by]').forEach(function(e){\
var c=document.querySelector('input[name=\"'+e.getAttribute('data-shown-by')+'\"]:checked');if(c)e.hidden=c.value!==e.getAttribute('data-shown-for');});}shown();\
function counts(){document.querySelectorAll('[data-gates-count]').forEach(function(c){var boxes=c.closest('details').querySelectorAll('.gates input[type=checkbox]');\
var on=0;boxes.forEach(function(b){if(b.checked)on++;});c.textContent=on+' of '+boxes.length+' '+(c.getAttribute('data-noun')||'rules')+' on';});}\
function mirror(t){if(t.type!=='checkbox'||!t.form)return;document.querySelectorAll('input[type=checkbox]').forEach(function(o){\
if(o!==t&&o.form===t.form&&o.name===t.name)o.checked=t.checked;});}/* same name, same form: a data-mirror box and its original */\
document.addEventListener('change',function(ev){mirror(ev.target);parts();shown();counts();var f=ev.target.form;if(!f||!f.hasAttribute('data-autosave'))return;\
var lines=[f.querySelector('.save-line')];document.querySelectorAll('[data-save-for=\"'+f.id+'\"]').forEach(function(l){lines.push(l);});\
function say(t){lines.forEach(function(l){if(l)l.textContent=t;});}say('Saving…');clearTimeout(f.fade);\
var body=new URLSearchParams(new FormData(f));body.append('reply','json');\
fetch(f.getAttribute('action'),{method:'POST',body:body}).then(function(r){return r.json();}).then(function(j){\
say(j.line);if(j.fade){f.fade=setTimeout(function(){say('');},2000);}\
}).catch(function(){say('Not saved: GitHoot did not answer. Is it still running?');});});\
document.querySelectorAll('[data-browse]').forEach(function(b){b.hidden=false;b.addEventListener('click',function(){\
var f=b.form,box=f.elements[b.getAttribute('data-browse')],line=f.querySelector('.save-line');function say(t){if(line)line.textContent=t;}\
var body=new URLSearchParams();body.append('action','browse');body.append('start',box.value||box.placeholder);body.append('reply','json');\
b.disabled=true;say('Choose a folder in the window GitHoot opened…');\
fetch(f.getAttribute('action'),{method:'POST',body:body}).then(function(r){return r.json();}).then(function(j){if(j.path)box.value=j.path;say(j.line);\
}).catch(function(){say('GitHoot did not answer. Is it still running?');}).finally(function(){b.disabled=false;});});});\
document.querySelectorAll('[data-logins]').forEach(function(fs){\
var box=fs.querySelector('input[name=\"'+fs.getAttribute('data-logins')+'\"]'),f=box&&box.form;if(!f)return;\
var holder=box.closest('label'),line=f.querySelector('.save-line'),seq=0,timer=0,act=-1,opts=[];\
var who=document.createElement('div');who.className='who';var typed=document.createElement('input');\
typed.type='text';typed.placeholder=box.placeholder;typed.spellcheck=false;typed.autocomplete='off';typed.setAttribute('aria-label',box.placeholder);\
var drop=document.createElement('div');drop.className='drop';drop.hidden=true;\
var spin=document.createElement('span');spin.className='spin';spin.setAttribute('aria-hidden','true');\
function busy(on){who.classList.toggle('busy',on);if(on)who.setAttribute('aria-busy','true');else who.removeAttribute('aria-busy');}\
holder.hidden=true;holder.parentNode.insertBefore(who,holder.nextSibling);\
function list(){return box.value.split(/[\\s,]+/).filter(function(x){return x;});}\
function changed(){if(line)line.textContent='Save to keep it.';}\
function profile(l){return l.slice(0,4)==='app/'?'https://github.com/apps/'+l.slice(4):'https://github.com/'+l;}\
function draw(){who.textContent='';list().forEach(function(l,i){var c=document.createElement('span');c.className='chip';var a=document.createElement('a');\
a.href=profile(l);a.target='_blank';a.rel='noopener noreferrer';a.title='Open '+l+' on GitHub';a.textContent=l;c.appendChild(a);\
var x=document.createElement('button');x.type='button';x.title='Remove '+l;x.textContent='\u{d7}';\
x.addEventListener('click',function(){var a=list();a.splice(i,1);box.value=a.join(', ');changed();draw();typed.focus();});c.appendChild(x);who.appendChild(c);});\
who.appendChild(typed);who.appendChild(spin);who.appendChild(drop);}\
function close(){drop.hidden=true;drop.textContent='';act=-1;opts=[];}\
function add(l){l=(l||'').trim();if(!l)return;if(l.slice(-5)==='[bot]')l='app/'+l.slice(0,-5);var a=list();\
if(!a.some(function(x){return x.toLowerCase()===l.toLowerCase();})){a.push(l);box.value=a.join(', ');changed();}typed.value='';close();draw();typed.focus();}\
function mark(){opts.forEach(function(o,i){o.classList.toggle('on',i===act);});}\
function show(j){drop.textContent='';opts=[];act=-1;[['near','People you work with'],['bots','Bots'],['everyone','Everyone on GitHub']].forEach(function(g){\
var ps=(j[g[0]]||[]).filter(function(p){return !list().some(function(x){return x.toLowerCase()===p.login.toLowerCase();});});if(!ps.length)return;\
var h=document.createElement('div');h.className='group';h.textContent=g[1];drop.appendChild(h);ps.forEach(function(p){var o=document.createElement('div');o.className='opt';\
var b=document.createElement('b');b.textContent=p.login;o.appendChild(b);var more=[p.name,p.org].filter(function(x){return x;}).join(' \u{b7} ');\
if(more){var s=document.createElement('span');s.textContent=more;o.appendChild(s);}o.addEventListener('mousedown',function(e){e.preventDefault();add(p.login);});\
opts.push(o);drop.appendChild(o);});});drop.hidden=!opts.length;if(opts.length){act=0;mark();}}\
function ask(){var q=typed.value.trim(),mine=++seq;if(!q){busy(false);return close();}busy(true);var body=new URLSearchParams();\
body.append('action','people');body.append('q',q);body.append('reply','json');\
fetch(f.getAttribute('action'),{method:'POST',body:body}).then(function(r){return r.json();}).then(function(j){if(mine===seq){busy(false);show(j);}}).catch(function(){if(mine===seq){busy(false);close();}});}\
typed.addEventListener('input',function(){clearTimeout(timer);timer=setTimeout(ask,250);});\
typed.addEventListener('blur',function(){setTimeout(close,100);});\
typed.addEventListener('keydown',function(e){if(e.key==='ArrowDown'||e.key==='ArrowUp'){if(!opts.length)return;e.preventDefault();\
act=(act+(e.key==='ArrowDown'?1:opts.length-1))%opts.length;mark();}\
else if(e.key==='Enter'||e.key===','||e.key===' '){e.preventDefault();add(act>=0&&opts[act]&&e.key==='Enter'?opts[act].querySelector('b').textContent:typed.value);}\
else if(e.key==='Escape'){close();}else if(e.key==='Backspace'&&!typed.value){var a=list();if(a.length){a.pop();box.value=a.join(', ');changed();draw();}}});\
draw();});\
})();";

/// Every section `settings` is cut into, each its own form posting to `place` with its index.
///
/// `value` gives the text the file holds for a key. `flash` is the line the last Save on this page
/// left, with the index of the section it belongs under.
pub fn sections(
    token: &str,
    place: &Place,
    settings: &'static [Setting],
    value: &dyn Fn(&Setting) -> String,
    flash: Option<&(usize, String)>,
) -> String {
    sections_with(token, place, settings, value, flash, &|_| None)
}

/// [`sections`], with `trouble` saying what is wrong with a setting on this machine, if anything. That
/// box is marked where it is drawn, with the reason under it.
pub fn sections_with(
    token: &str,
    place: &Place,
    settings: &'static [Setting],
    value: &dyn Fn(&Setting) -> String,
    flash: Option<&(usize, String)>,
    trouble: &dyn Fn(&Setting) -> Option<String>,
) -> String {
    crate::setting::groups(settings)
        .into_iter()
        .enumerate()
        .map(|(i, (title, members))| {
            // A section of steps is drawn as a rule line rather than as a list of checkboxes.
            let fields: String = if members.iter().all(|s| matches!(s.kind, Kind::Step { .. })) {
                rule_line(title, &members, value)
            } else {
                members.iter().map(|s| field(s, &value(s), trouble(s).as_deref())).collect()
            };
            let line = match flash {
                Some((at, line)) if *at == i => esc(line),
                _ => String::new(),
            };
            // No text box in it: the section saves as it changes, and the script hides its button.
            let auto = if members.iter().any(|s| matches!(s.kind, Kind::Text { .. } | Kind::Folder { .. } | Kind::Logins { .. })) { "" } else { " data-autosave" };
            // The green bar's rules wear the bar itself in front of their title.
            let mark = if title == crate::config::GREEN_RULES_GROUP {
                "<span class=\"bar-mark bar-merge\" aria-hidden=\"true\"></span>"
            } else if title == crate::config::RED_RULES_GROUP {
                "<span class=\"bar-mark bar-review\" aria-hidden=\"true\"></span>"
            } else {
                ""
            };
            format!(
                "<section class=\"block\" id=\"s{i}\"><h2 class=\"section\">{mark}{}</h2><div class=\"card\">\
                 <form id=\"form-s{i}\" method=\"post\" action=\"/{}/{}\"{auto}><input type=\"hidden\" name=\"section\" value=\"{i}\">{fields}\
                 <div class=\"actions\"><button class=\"small save\" type=\"submit\">Save</button>\
                 <span class=\"save-line\" aria-live=\"polite\">{line}</span></div></form></div></section>\n",
                esc(title),
                esc(token),
                place.path(),
            )
        })
        .collect()
}

/// How one bar's line reads: what its folded row says, the fixed steps it opens with, the colour of
/// its end node and what the end is called. Red and green are paths a pull request walks to the bar;
/// see `amber_line` for the one bar that is a list of reasons instead.
struct Line {
    summary: &'static str,
    /// The line under the summary. Red's rules act on red only; green's act on green and amber.
    lead: &'static str,
    fixed: &'static [(&'static str, &'static str)],
    end: &'static str,
    bar: &'static str,
}

fn line_for(group: &str) -> Line {
    if group == crate::config::RED_RULES_GROUP {
        Line {
            summary: "What a review request has to pass to light the red bar",
            lead: "A step you switch off is no longer checked.",
            fixed: &[("A review was asked of you", ""), ("You have not given it yet", "")],
            end: "Red bar",
            bar: "review",
        }
    } else {
        Line {
            summary: "What one of your pull requests has to pass to light the green bar",
            lead: "A step you switch off is ignored on both bars.",
            fixed: &[("Somebody approved it", ""), ("Nobody's objection stands", "else amber")],
            end: "Green bar",
            bar: "merge",
        }
    }
}

/// The badge naming the portals a step works on, when not all of them. A switch that does nothing
/// for the portal you use says so rather than looking broken.
fn portal_badge(key: &str) -> String {
    crate::config::step_portals(key)
        .map(|kinds| {
            let names: Vec<&str> = kinds.iter().map(|k| k.display_name()).collect();
            format!("<span class=\"gate-portal\">{}</span>", esc(&names.join(" · ")))
        })
        .unwrap_or_default()
}

/// The fold every bar's line sits in: one row that says how it is set, opened on a click. The count
/// is kept in step by the site script as boxes are ticked, so the closed row never lies.
fn fold(summary: &str, count: String, noun: &str, lead: &str, bar: &str, items: String, end: &str) -> String {
    // "rules" is what the script assumes; any other word travels with the count so a recount keeps it.
    let noun_attr = if noun == "rules" { String::new() } else { format!(" data-noun=\"{noun}\"") };
    format!(
        "<details class=\"gates-fold\"><summary><span class=\"gates-sum\">{summary}</span>\
         <span class=\"gates-count\" data-gates-count{noun_attr}>{count}</span></summary>\
         <p class=\"sub gate-lead\">{lead}</p><ol class=\"gates gates-{bar}\">{items}\
         <li class=\"gate end\"><span class=\"gate-node\" aria-hidden=\"true\"></span><span class=\"gate-text\">{end}</span></li></ol></details>"
    )
}

fn fixed_step(text: &str, otherwise: &str) -> String {
    let chip = if otherwise.is_empty() { String::new() } else { format!("<span class=\"gate-else else-amber\">{otherwise}</span>") };
    format!(
        "<li class=\"gate fixed\"><span class=\"gate-node\" aria-hidden=\"true\"></span><span class=\"gate-text\">{}</span>{chip}</li>",
        esc(text)
    )
}

fn switch_step(key: &str, label: &str, on: bool, form: Option<&str>, otherwise: &str, help: &str) -> String {
    let tone = if otherwise.contains("amber") { "else-amber" } else { "else-wait" };
    let bound = form.map(|id| format!(" form=\"{}\" data-mirror", esc(id))).unwrap_or_default();
    format!(
        "<li class=\"gate\"><label class=\"gate-row\"><input type=\"checkbox\" name=\"{}\" value=\"on\"{bound}{}>\
         <span class=\"gate-title\"><span class=\"gate-text\">{}</span>{}</span></label>\
         <span class=\"gate-else {tone}\">{}</span><p class=\"sub gate-help\">{}</p></li>",
        esc(key),
        if on { " checked" } else { "" },
        esc(label),
        portal_badge(key),
        esc(otherwise),
        esc(help),
    )
}

/// A bar's rules as the path a pull request walks to it, top to bottom: the fixed steps that define
/// the bar (dots, not switches), then one switch per rule with what happens to a pull request that
/// fails it, ending at the bar itself.
///
/// The order is who decides: people, then git, then CI, then bots. It is not a ladder: every switch
/// is independent. A rule switched off fades and its stretch of the line turns dashed.
fn rule_line(group: &str, steps: &[&'static Setting], value: &dyn Fn(&Setting) -> String) -> String {
    let line = line_for(group);
    // The amber bar's own rules are saved by this form but drawn on the amber line (`amber_line`).
    let steps: Vec<&'static Setting> = steps.iter().copied().filter(|s| !crate::config::AMBER_ONLY.contains(&s.key)).collect();
    let on = steps.iter().filter(|s| crate::setting::flag(s.kind, &value(s))).count();
    let mut items: String = line.fixed.iter().map(|(text, otherwise)| fixed_step(text, otherwise)).collect();
    for s in &steps {
        let Kind::Step { otherwise, .. } = s.kind else { continue };
        items.push_str(&switch_step(s.key, s.label, crate::setting::flag(s.kind, &value(s)), None, otherwise, s.help));
    }
    fold(
        line.summary,
        format!("{on} of {} rules on", steps.len()),
        "rules",
        line.lead,
        line.bar,
        items,
        line.end,
    )
}

/// The amber bar is a list of reasons, not a path: any one puts a pull request there. Three of them
/// are the green bar's own switches, because each rule acts on both bars, so they are drawn here as
/// the very same inputs, bound to the green section's form (`form="…"`). One setting, one answer,
/// shown in both places; the site script keeps the two boxes in step.
///
/// Amber's own rules (`config::AMBER_ONLY`) are bound to the same form but drawn here alone, at the
/// top and standalone, because each narrows several reasons rather than belonging to one.
fn amber_line(green_form: &str, value: &dyn Fn(&str) -> String) -> String {
    const REASONS: [(&str, &str, &str); 3] = [
        ("ruleConflicts", "A merge conflict", "With the branch it merges into."),
        ("ruleFailedChecks", "Checks failed", "Red CI is work, approved or not. It is never good news."),
        ("copilotReviews", "Automatic reviewer's comments open", "Copilot reviews by commenting, never by a verdict. Open, current comments count."),
    ];
    let on = |key: &str| crate::config::is_on_or_default(&value(key));
    let own = |key: &str| {
        let s = crate::config::GENERAL.iter().find(|s| s.key == key).expect("amber's own rules are declared");
        let Kind::Step { otherwise, .. } = s.kind else { unreachable!("amber's own rules are steps") };
        switch_step(s.key, s.label, on(s.key), Some(green_form), otherwise, s.help)
    };
    let [need_reviewer, skip_drafts] = crate::config::AMBER_ONLY;
    let mut items = own(skip_drafts);
    items.push_str(&own(need_reviewer));
    items.push_str(&fixed_step("A reviewer's request for changes stands", ""));
    for (key, label, help) in REASONS {
        items.push_str(&switch_step(key, label, on(key), Some(green_form), "also off green", help));
    }
    let total = REASONS.len() + crate::config::AMBER_ONLY.len();
    let count = REASONS.iter().map(|(key, _, _)| *key).chain(crate::config::AMBER_ONLY).filter(|key| on(key)).count();
    fold(
        "Any one of these puts one of your pull requests on the amber bar",
        format!("{count} of {total} switches on"),
        "switches",
        "A request for changes stands until you ask that reviewer for their review again. The switches here are the green bar's own: one setting, both bars.",
        "changes",
        items,
        "Amber bar",
    )
}

/// One declared setting as its control, showing `value`, with its help underneath.
fn field(s: &Setting, value: &str, trouble: Option<&str>) -> String {
    let help = if s.help.is_empty() { String::new() } else { format!("<p class=\"sub help\">{}</p>", esc(s.help)) };
    let checked = |on: bool| if on { " checked" } else { "" };
    let key = esc(s.key);
    // What is wrong with it goes right under the box, ahead of the help, and the box points at it.
    let (bad, invalid, why) = match trouble {
        Some(why) => (
            format!(" bad\" id=\"field-{key}"),
            format!(" aria-invalid=\"true\" aria-describedby=\"why-{key}\""),
            format!("<p class=\"sub why\" id=\"why-{key}\">{}</p>", esc(why)),
        ),
        None => (String::new(), String::new(), String::new()),
    };
    match s.kind {
        Kind::Text { .. } | Kind::Folder { .. } => {}
        // Only text and folders can be wrong on this machine today. Anything else still says so.
        _ if trouble.is_some() => return format!("<div id=\"field-{key}\">{}{why}</div>", field(s, value, None)),
        _ => {}
    }
    match s.kind {
        Kind::Flag { .. } | Kind::Step { .. } => format!(
            "<label class=\"row\"><input type=\"checkbox\" name=\"{}\" value=\"on\"{}> {}</label>{help}",
            esc(s.key),
            checked(crate::setting::flag(s.kind, value)),
            esc(s.label)
        ),
        Kind::Text { placeholder } => format!(
            "<label class=\"path{bad}\"><span>{}</span><input type=\"text\" name=\"{key}\" value=\"{}\" placeholder=\"{}\" spellcheck=\"false\"{invalid}></label>{why}{help}",
            esc(s.label),
            esc(value),
            esc(placeholder)
        ),
        // Hidden until the script reveals it: without the script it could do nothing.
        Kind::Folder { placeholder } => format!(
            "<label class=\"path{bad}\"><span>{}</span><input type=\"text\" name=\"{key}\" value=\"{}\" placeholder=\"{}\" spellcheck=\"false\"{invalid}>\
             <button class=\"small ghost\" type=\"button\" data-browse=\"{key}\" hidden>Browse…</button></label>{why}{help}",
            esc(s.label),
            esc(value),
            esc(placeholder)
        ),
        // A comma list the script turns into chips with a type-ahead; without it, it is that list.
        Kind::Logins { placeholder } => format!(
            "<fieldset data-logins=\"{key}\"><legend>{}</legend>{help}<label class=\"path\"><span>Logins, comma separated</span>\
             <input type=\"text\" name=\"{key}\" value=\"{}\" placeholder=\"{}\" spellcheck=\"false\" autocomplete=\"off\"></label></fieldset>",
            esc(s.label),
            esc(value),
            esc(placeholder)
        ),
        Kind::Choice { options } => {
            // Nothing in the file, or a value it does not offer, is the first option: the default.
            let value = if options.iter().any(|(v, _)| *v == value) { value } else { options.first().map_or("", |(v, _)| *v) };
            let radios: String = options
                .iter()
                .map(|(v, label)| {
                    format!(
                        "<label class=\"row\"><input type=\"radio\" name=\"{}\" value=\"{}\"{}> {}</label>",
                        esc(s.key),
                        esc(v),
                        checked(*v == value),
                        esc(label)
                    )
                })
                .collect();
            format!("<fieldset><legend>{}</legend>{radios}</fieldset>{help}", esc(s.label))
        }
        // Nothing ticked until it is chosen, and a fixed anchor, so a notification can lead here.
        Kind::Pick { options, confirm } => {
            let radios: String = options
                .iter()
                .map(|(v, label)| {
                    let ask = match confirm {
                        Some((risky, question)) if risky == *v => format!(" data-confirm=\"{}\"", esc(question)),
                        _ => String::new(),
                    };
                    format!(
                        "<label class=\"row\"><input type=\"radio\" name=\"{key}\" value=\"{}\"{}{ask}> {}</label>",
                        esc(v),
                        checked(*v == value),
                        esc(label)
                    )
                })
                .collect();
            format!("<fieldset id=\"field-{key}\" data-pick><legend>{}</legend>{radios}</fieldset>{help}", esc(s.label))
        }
        Kind::Parts { options, whole, some } => {
            let ticked: Vec<&str> = crate::setting::split(value).collect();
            let boxes: String = options
                .iter()
                .map(|o| {
                    format!(
                        "<label class=\"row\"><input type=\"checkbox\" name=\"{}\" value=\"{}\"{}> {}</label>",
                        esc(s.key),
                        esc(o),
                        checked(ticked.contains(o)),
                        esc(o)
                    )
                })
                .collect();
            let scope = |v: &str, label: &str, on: bool| {
                format!(
                    "<label class=\"row\"><input type=\"radio\" name=\"{}.scope\" value=\"{v}\"{}> {}</label>",
                    esc(s.key),
                    checked(on),
                    esc(label)
                )
            };
            format!(
                "<fieldset data-parts><legend>{}</legend>{help}{}{}<div class=\"boxes\">{boxes}</div></fieldset>",
                esc(s.label),
                scope("all", whole, ticked.is_empty()),
                scope("some", some, !ticked.is_empty()),
            )
        }
    }
}

// ── One line after a press ───────────────────────────────────────────────────

/// The line a press left for its page, by page path: which section it belongs under, and what it
/// says. Taken once, so a reload does not repeat it.
static FLASH: std::sync::Mutex<BTreeMap<String, (usize, String)>> = std::sync::Mutex::new(BTreeMap::new());

pub fn flash(place: &Place, section: usize, line: String) {
    if let Ok(mut m) = FLASH.lock() {
        m.insert(place.path(), (section, line));
    }
}

pub fn take_flash(place: &Place) -> Option<(usize, String)> {
    FLASH.lock().ok().and_then(|mut m| m.remove(&place.path()))
}

// ── The plain pages ──────────────────────────────────────────────────────────

/// General: what the tray shows and does.
pub fn general_page(site: &Site, cfg: &crate::config::Config, flash: Option<&(usize, String)>) -> String {
    let value = |s: &Setting| crate::config::value_of(cfg, s.key);
    // The amber bar's reasons follow the green bar's section, bound to its form: see `amber_line`.
    let green = crate::setting::groups(crate::config::GENERAL)
        .iter()
        .position(|(title, _)| *title == crate::config::GREEN_RULES_GROUP)
        .expect("General declares the green bar's rules");
    let amber = amber_line(&format!("form-s{green}"), &|key| crate::config::value_of(cfg, key));
    let body = format!(
        "<p class=\"sub lead\">What the tray shows and does. Changes save as you make them.</p>\n{}\
         <section class=\"block\" id=\"amber\"><h2 class=\"section\"><span class=\"bar-mark bar-changes\" aria-hidden=\"true\"></span>\
         What makes a pull request amber</h2><div class=\"card\">{amber}<div class=\"actions auto\">\
         <span class=\"save-line\" aria-live=\"polite\" data-save-for=\"form-s{green}\"></span></div></div></section>\n",
        sections(site.token, &Place::General, crate::config::GENERAL, &value, flash)
    );
    layout(site, &Place::General, "General", None, &body)
}

/// Advanced: the settings that open something or change what is written, rather than what is shown.
pub fn advanced_page(site: &Site, cfg: &crate::config::Config, flash: Option<&(usize, String)>) -> String {
    let value = |s: &Setting| crate::config::value_of(cfg, s.key);
    let body = format!(
        "<p class=\"sub lead\">Settings you rarely need. Both take effect after a restart.</p>\n{}",
        sections(site.token, &Place::Advanced, crate::config::ADVANCED, &value, flash)
    );
    let note = "Written to <code>config.txt</code>, one line per changed setting — your comments and any \
                keys this version has never heard of are left alone.";
    layout_with_note(site, &Place::Advanced, "Advanced", None, &body, note)
}

/// One row of the muted page: a live mute, and the pull request it names if a bar still holds it.
pub struct MutedRow<'a> {
    pub key: &'a str,
    pub mute: &'a crate::mute::Mute,
    /// The bar it was found in, the entry, and that portal's link prefix. `None` when no bar holds it
    /// any more, typically because it was merged or closed while muted.
    pub found: Option<(crate::state::PrAxis, &'a crate::portal::types::PrEntry, &'a str)>,
    /// The link prefix of the portal the mute names, so a row no bar holds can still link its title.
    /// `None` when the mute names no portal, or one that is no longer configured.
    pub gone_prefix: Option<&'a str>,
}

/// Every muted pull request in one place, across all three bars, each with Unmute.
///
/// This exists because a muted pull request can otherwise be unreachable: an empty bar hides its
/// menu entry, so a bar whose only pull request is muted has no page to unmute it from. Reached from
/// the sidebar, and from the muted section of any bar.
pub fn muted_page(site: &Site, rows: &[MutedRow], now_unix: u64) -> String {
    use crate::state::PrAxis;
    let token = site.token;
    let mut h = String::from(
        "<p class=\"sub lead\">A muted pull request stays out of its bar until the mute ends, then comes back as new.</p>\n",
    );
    if rows.is_empty() {
        h.push_str("<div class=\"empty\"><p>Nothing is muted.</p></div>\n");
    }
    let unmute = |key: &str, until: u64| {
        format!(
            "<div class=\"mute\">Muted, back in {} <form method=\"post\" action=\"/{}/muted\">\
             <input type=\"hidden\" name=\"key\" value=\"{}\"><button class=\"link\" type=\"submit\">Unmute</button></form></div>",
            esc(&crate::mute::remaining(until, now_unix)),
            esc(token),
            esc(key)
        )
    };
    for axis in PrAxis::ALL {
        let here: Vec<_> = rows.iter().filter(|r| r.found.is_some_and(|(a, _, _)| a == axis)).collect();
        if here.is_empty() {
            continue;
        }
        h.push_str(&format!("<h2 class=\"section\">{}</h2>\n", esc(crate::page::heading(axis))));
        for r in here {
            let (_, e, prefix) = r.found.expect("filtered to found rows");
            h.push_str(&crate::page::card(e, axis, prefix, now_unix, &unmute(r.key, r.mute.until)));
        }
    }
    let gone: Vec<_> = rows.iter().filter(|r| r.found.is_none()).collect();
    if !gone.is_empty() {
        h.push_str("<h2 class=\"section\">No longer in any bar</h2>\n");
        h.push_str(
            "<p class=\"sub\">Merged, closed, or simply not waiting on you right now. Each is removed a week after \
             it left, or when its mute ends; unmute it to have it count as new the next time it turns up.</p>\n",
        );
        for r in gone {
            let m = r.mute;
            // A URL that is not the portal's own is shown but not offered as a link, as on every card.
            let link = m.url.as_deref().zip(r.gone_prefix).and_then(|(url, prefix)| crate::page::safe_url(url, prefix));
            let headline = match (m.title.as_deref(), link) {
                (Some(title), Some(url)) => format!("<a href=\"{}\" rel=\"noreferrer\">{}</a>", esc(url), esc(title)),
                (Some(title), None) => esc(title),
                (None, Some(url)) => format!("<a href=\"{}\" rel=\"noreferrer\">{}</a>", esc(url), esc(url)),
                (None, None) => format!("<code>{}</code>", esc(r.key)),
            };
            let meta = match m.removed_at() {
                Some(at) => format!(
                    "<div class=\"meta\"><span>Gone from your bars</span><span>removed in {}</span></div>",
                    esc(&crate::mute::remaining(at, now_unix))
                ),
                None => String::new(),
            };
            h.push_str(&format!("<div class=\"card\"><h2>{headline}</h2>{meta}{}</div>\n", unmute(r.key, m.until)));
        }
    }
    layout(site, &Place::Muted, "Muted pull requests", None, &h)
}

/// A gear, drawn in `currentColor` so it follows the text in both themes. Inline, because the page
/// loads nothing it does not carry, and hidden from screen readers, which get the link's label.
pub const GEAR: &str = "<svg viewBox=\"0 0 24 24\" aria-hidden=\"true\" fill=\"none\" stroke=\"currentColor\" \
stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><circle cx=\"12\" cy=\"12\" r=\"3\"/>\
<path d=\"M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 \
1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83\
l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82\
l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 \
1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 \
1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z\"/></svg>";

/// The ⚙ Settings button on a collection's card: a button, not the name as a link, because nothing
/// about a bold word says "click here to set this up".
pub fn settings_button(token: &str, path: &str, name: &str) -> String {
    format!(
        "<a class=\"ghost\" href=\"/{}/{}\" aria-label=\"{} settings\">{GEAR}Settings</a>",
        esc(token),
        esc(path),
        esc(name)
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn site() -> Site<'static> {
        Site { token: "tok", nonce: "", portals: vec![("github".into(), "GitHub".into(), true)], muted: 2, update: None }
    }

    /// A muted pull request that left every bar keeps the title and link it had when it was muted,
    /// says it is gone, and says when it will be dropped. Unmute still names it by key.
    #[test]
    fn a_gone_mute_keeps_its_title_and_link_and_says_when_it_goes() {
        let now = 1_758_499_200;
        let about = crate::mute::About {
            portal: "github".into(),
            url: "https://github.com/o/r/pull/7".into(),
            title: Some("Teach the owl to <hoot>".into()),
        };
        let mut mute = crate::mute::Mute::new(now + 30 * 86_400, Some(about));
        mute.gone_since = Some(now - 86_400);
        let rows = [MutedRow { key: "PR_kwDOx", mute: &mute, found: None, gone_prefix: Some("https://github.com/") }];

        let html = muted_page(&site(), &rows, now);
        assert!(
            html.contains(r#"<a href="https://github.com/o/r/pull/7" rel="noreferrer">Teach the owl to &lt;hoot&gt;</a>"#),
            "{html}"
        );
        assert!(html.contains("Gone from your bars"), "{html}");
        assert!(html.contains("removed in 6 days"), "{html}");
        assert!(!html.contains("<code>PR_kwDOx</code>"), "the bare key is only the fallback: {html}");
        assert!(html.contains(r#"name="key" value="PR_kwDOx""#), "Unmute still names it: {html}");
    }

    /// A line from an older version has no title to show, so the key stays the headline.
    #[test]
    fn a_gone_mute_without_a_title_still_shows_its_key() {
        let now = 1_758_499_200;
        let mute = crate::mute::Mute::new(now + 86_400, None);
        let rows = [MutedRow { key: "PR_old", mute: &mute, found: None, gone_prefix: None }];
        let html = muted_page(&site(), &rows, now);
        assert!(html.contains("<code>PR_old</code>"), "{html}");
    }

    /// A section of checkboxes and choices saves as it changes: the form says so, its Save button is
    /// marked for the script to hide, and the line that reports the save is always there to fill.
    #[test]
    fn a_section_without_text_saves_as_it_changes() {
        let value = |_: &Setting| "on".to_string();
        let html = sections("tok", &Place::General, crate::config::GENERAL, &value, None);
        assert!(html.contains(r#"<form id="form-s0" method="post" action="/tok/general" data-autosave>"#), "{html}");
        assert!(html.contains(r#"<button class="small save" type="submit">Save</button>"#), "{html}");
        assert!(html.contains(r#"<span class="save-line" aria-live="polite"></span>"#), "{html}");
    }

    /// Text is saved on purpose, not on every keystroke: a section with a text box keeps its button.
    #[test]
    fn a_section_with_text_keeps_its_save_button() {
        static TEXTY: [Setting; 2] = [
            Setting { key: "a", label: "A", kind: Kind::Flag { default_on: true }, help: "", group: "G", live: true },
            Setting { key: "b", label: "B", kind: Kind::Text { placeholder: "" }, help: "", group: "G", live: true },
        ];
        let value = |_: &Setting| String::new();
        let html = sections("tok", &Place::General, &TEXTY, &value, None);
        assert!(!html.contains("data-autosave"), "{html}");
    }

    /// The outage list says what empty means as a choice, and lays its boxes out in columns under
    /// "Only these", which the script shows only while it is chosen.
    #[test]
    fn a_parts_list_offers_the_whole_or_only_these() {
        static SCOPED: [Setting; 1] = [Setting {
            key: "parts",
            label: "Parts",
            kind: Kind::Parts { options: &["API", "Pages"], whole: "Everything", some: "Only these" },
            help: "",
            group: "G",
            live: false,
        }];
        let whole = sections("tok", &Place::General, &SCOPED, &|_| String::new(), None);
        assert!(whole.contains("<fieldset data-parts>"), "{whole}");
        assert!(whole.contains(r#"<input type="radio" name="parts.scope" value="all" checked> Everything"#), "{whole}");
        assert!(whole.contains(r#"<input type="radio" name="parts.scope" value="some"> Only these"#), "{whole}");
        assert!(whole.contains(r#"<div class="boxes">"#), "{whole}");
        let some = sections("tok", &Place::General, &SCOPED, &|_| "Pages".to_string(), None);
        assert!(some.contains(r#"value="some" checked> Only these"#), "{some}");
        assert!(some.contains(r#"<input type="checkbox" name="parts" value="Pages" checked> Pages"#), "{some}");
    }

    /// On a narrow window the sidebar folds into a row of pills, where an item would read as an equal
    /// of the pages. Each item carries its collection's name for that row, hidden on a wide one.
    #[test]
    fn an_item_in_the_sidebar_carries_its_collections_name_for_the_narrow_row() {
        let html = sidebar(&site(), &Place::General);
        assert!(html.contains(r#"href="/tok/portals/github"><span class="up-name">Portals › </span>GitHub</a>"#), "{html}");
        assert!(html.contains(r#"href="/tok/agents">Agents</a>"#), "a page of its own, no collection to name: {html}");
    }

    /// The green bar's rules are drawn as the path a pull request walks to green: two fixed steps,
    /// then one switch per rule with what happens when it fails, ending at the green bar. One form
    /// that saves as it changes.
    #[test]
    fn the_green_bar_rules_are_drawn_as_a_line_to_green() {
        let value = |s: &Setting| if s.key == "ruleRunningChecks" { "off".to_string() } else { "on".to_string() };
        let html = sections("tok", &Place::General, crate::config::GENERAL, &value, None);
        let at = html.find(r#"<ol class="gates gates-merge">"#).expect("the green line");
        let line = &html[at..at + html[at..].find("</ol>").unwrap()];
        let order: Vec<usize> = ["Somebody approved it", "Nobody&#39;s objection stands", "No merge conflict", "Checks did not fail", "Checks have finished", "Automatic reviewer&#39;s comments resolved", "Green bar"]
            .iter()
            .map(|label| line.find(label).unwrap_or_else(|| panic!("{label} missing: {line}")))
            .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "in order: {order:?}");
        assert!(line.contains(r#"<li class="gate fixed">"#), "fixed steps are dots, not switches");
        assert!(line.contains(r#"<input type="checkbox" name="ruleConflicts" value="on" checked>"#), "{line}");
        assert!(line.contains(r#"<input type="checkbox" name="ruleRunningChecks" value="on">"#), "off: unticked");
        assert!(line.contains(r#"<span class="gate-else else-amber">else amber</span>"#), "{line}");
        assert!(line.contains(r#"<span class="gate-else else-wait">else waits</span>"#), "{line}");
        assert!(line.contains(r#"<li class="gate end">"#), "{line}");
        // A step only some portals can judge carries a badge naming them; the others carry none.
        assert!(line.contains(r#"comments resolved</span><span class="gate-portal">GitHub</span>"#), "{line}");
        assert_eq!(line.matches("gate-portal").count(), 1, "only the Copilot step is portal-specific today");
        let form = &html[..at];
        assert!(form[form.rfind("<form").unwrap()..].contains("data-autosave"), "saves as it changes");
    }

    /// The green bar's line is folded away by default, to one row that still says how it is set,
    /// and opens on a click. The count is kept in step by the site script as boxes are ticked.
    #[test]
    fn the_green_bar_rules_are_folded_away_by_default_with_a_count() {
        let value = |s: &Setting| if s.key == "ruleRunningChecks" { "off".to_string() } else { "on".to_string() };
        let html = sections("tok", &Place::General, crate::config::GENERAL, &value, None);
        let green = html.find("bar-mark bar-merge").expect("the green section");
        let at = green + html[green..].find(r#"<details class="gates-fold">"#).expect("folded, and closed: no open attribute");
        let fold = &html[at..at + html[at..].find("</details>").unwrap()];
        assert!(fold.contains(r#"<span class="gates-count" data-gates-count>4 of 5 rules on</span>"#), "{fold}");
        assert!(fold.find("<summary").unwrap() < fold.find(r#"<ol class="gates gates-merge">"#).unwrap(), "the line is inside the fold");
        let html_all_on = sections("tok", &Place::General, crate::config::GENERAL, &|_| "on".to_string(), None);
        assert!(html_all_on.contains(">5 of 5 rules on<"));
        // Green's own draft rule is on its line; amber's own rules are drawn on amber's line only.
        assert!(fold.contains(r#"name="ruleGreenSkipDrafts""#), "{fold}");
        for key in crate::config::AMBER_ONLY {
            assert!(!fold.contains(&format!(r#"name="{key}""#)), "{key} is amber's: {fold}");
        }
        assert!(SITE_SCRIPT.contains("data-gates-count"), "the count follows the boxes");
        // The section is about the green bar, so its title wears it: the tray's own pill, in its green.
        assert!(html.contains(r#"<h2 class="section"><span class="bar-mark bar-merge" aria-hidden="true"></span>What makes a pull request green</h2>"#), "{html}");
    }

    /// All three bars get their line, in bar order, each folded, each wearing its bar. Red is a path
    /// like green; amber is a list of reasons whose switches are the very same inputs as green's,
    /// bound to green's form, so one setting never shows two answers.
    #[test]
    fn each_bar_has_its_folded_line_in_bar_order() {
        let cfg = crate::config::Config::from_text("ruleRedSkipDrafts=off\n");
        let html = general_page(&site(), &cfg, None);
        let red = html.find("bar-mark bar-review").expect("red");
        let green = html.find("bar-mark bar-merge").expect("green");
        let amber = html.find("bar-mark bar-changes").expect("amber");
        assert!(red < green && green < amber, "bar order");
        assert_eq!(html.matches(r#"<details class="gates-fold">"#).count(), 3, "all folded");
        assert!(html.contains(">1 of 2 rules on<"), "red counts its own switches: {html}");
        assert!(!html.contains("Not opened by a bot"), "the bot switch is gone");
        assert!(html[red..green].contains(r#"name="ruleRedSkipDrafts""#), "red's own draft rule");
        for text in ["A review was asked of you", "You have not given it yet", "Team requests count", "Red bar"] {
            assert!(html[red..green].contains(text), "{text}");
        }
        let amber_html = &html[amber..];
        for text in ["A reviewer&#39;s request for changes stands", "Amber bar"] {
            assert!(amber_html.contains(text), "{text}: {amber_html}");
        }
        let green_form = html[green..amber].find("<form").map(|i| &html[green + i..]).expect("green's form");
        let id = green_form.split("id=\"").nth(1).and_then(|r| r.split('"').next()).expect("the form has an id");
        for key in ["ruleConflicts", "ruleFailedChecks", "copilotReviews", "ruleAmberNeedReviewer", "ruleAmberSkipDrafts"] {
            assert!(amber_html.contains(&format!(r#"name="{key}" value="on" form="{id}""#)), "{key} bound to green's form: {amber_html}");
        }
        assert!(amber_html.contains(r#"<span class="gate-else else-wait">also off green</span>"#));
        // Amber's own rules stand alone at the top, ahead of every reason they narrow, and no reason
        // carries the reviewer condition in its own label any more.
        let reviewer = amber_html.find(r#"name="ruleAmberNeedReviewer""#).unwrap();
        let drafts = amber_html.find(r#"name="ruleAmberSkipDrafts""#).unwrap();
        let first_reason = amber_html.find(r#"name="ruleConflicts""#).unwrap();
        assert!(drafts < first_reason && reviewer < first_reason, "{amber_html}");
        assert!(amber_html.contains(">A merge conflict<"), "{amber_html}");
        assert!(!amber_html.contains("A merge conflict while somebody reviews it"), "{amber_html}");
        // The amber count keeps its own word when the script recounts it, and counts every box.
        assert!(amber_html.contains(r#"data-gates-count data-noun="switches">5 of 5 switches on<"#), "{amber_html}");
        assert!(SITE_SCRIPT.contains("data-noun"));
        // Red's rules act on red only, so its lead says so; amber reports saves in its own card.
        assert!(html[red..green].contains("A step you switch off is no longer checked."), "red's own lead");
        assert!(!html[red..green].contains("both bars"), "red's rules do not touch the other bars");
        assert!(amber_html.contains(&format!(r#"<span class="save-line" aria-live="polite" data-save-for="{id}"></span>"#)), "{amber_html}");
        assert!(SITE_SCRIPT.contains("data-save-for"));
        assert!(SITE_SCRIPT.contains("data-mirror") || SITE_SCRIPT.contains("same name"), "shared switches stay in step");
    }

    /// Every page carries the site script when it has a nonce, and nothing without one.
    #[test]
    fn every_page_carries_the_site_script_with_a_nonce() {
        let html = layout(&Site { nonce: "n", ..site() }, &Place::Muted, "Muted", None, "");
        assert!(html.contains("<script nonce=\"n\">") && html.contains("form[data-autosave]"), "{html}");
        assert!(!layout(&site(), &Place::Muted, "Muted", None, "").contains("<script"));
    }

    #[test]
    fn every_page_has_one_path_and_parses_back_from_it() {
        let places = [
            Place::General,
            Place::Portals,
            Place::Portal("github".into()),
            Place::Agents,
            Place::Muted,
            Place::Updates,
            Place::Advanced,
        ];
        for place in places {
            let path = place.path();
            let (leaf, tail) = match path.split_once('/') {
                Some((l, t)) => (l.to_string(), Some(t.to_string())),
                None => (path.clone(), None),
            };
            assert_eq!(Place::parse(&leaf, tail.as_deref()), Some(place), "{path}");
        }
    }

    /// Only words, only ids the registry knows, and nothing the old pages were called.
    #[test]
    fn anything_else_is_not_a_page() {
        for (leaf, tail) in [
            ("settings", None),
            ("accounts", None),
            ("dispatcher", None),
            ("integrations", Some("nope")),
            ("integrations", Some("HERDR")),
            ("portals", Some("../x")),
            ("portals", Some("")),
            ("portals", Some("Git Hub")),
            ("general", Some("x")),
            ("muted", Some("x")),
        ] {
            assert_eq!(Place::parse(leaf, tail), None, "{leaf}/{tail:?}");
        }
    }

    #[test]
    fn the_sidebar_lists_every_page_with_items_under_their_collection() {
        let html = sidebar(&site(), &Place::General);
        let order = ["/tok/general\"", "/tok/portals\"", "/tok/portals/github\"", "/tok/agents\"", "/tok/muted\"", "/tok/updates\"", "/tok/advanced\""];
        let mut at = 0;
        for href in order {
            let found = html[at..].find(href).unwrap_or_else(|| panic!("{href} missing or out of order in {html}"));
            at += found + href.len();
        }
        assert!(html.contains(r#"class="child""#), "items sit under their collection");
        assert!(html.contains(">Muted (2)<"));
        assert!(!html.contains("welcome"), "the welcome page pops up once and is not a setting: {html}");
    }

    /// Where you are is marked twice: the page itself, and the collection it sits in.
    #[test]
    fn the_sidebar_marks_the_page_and_the_collection_it_sits_in() {
        let html = sidebar(&site(), &Place::Portal("github".into()));
        assert!(html.contains(r#"<a class="child on" aria-current="page" href="/tok/portals/github">"#), "{html}");
        assert!(html.contains(r#"<a class="up" href="/tok/portals">Portals</a>"#), "{html}");
        assert_eq!(html.matches("aria-current").count(), 1);
    }

    /// Agents is always in the sidebar, on or off, between Portals and Muted: it is part of GitHoot, and
    /// its page is where you switch it on. There is no Integrations entry any more.
    #[test]
    fn the_sidebar_has_agents_between_portals_and_muted_and_no_integrations() {
        let html = sidebar(&site(), &Place::General);
        let portals = html.find("/tok/portals\"").unwrap();
        let agents = html.find(r#"href="/tok/agents">Agents</a>"#).expect("always there");
        let muted = html.find("/tok/muted").unwrap();
        assert!(portals < agents && agents < muted, "{html}");
        assert!(!html.contains("integrations"), "{html}");
    }

    /// The same for portals: only those you are signed in to, plus the page you are on. The list page
    /// is where a portal waiting for a sign-in is found and signed in to.
    #[test]
    fn the_sidebar_lists_only_signed_in_portals_and_the_one_you_are_on() {
        let out = Site { portals: vec![("github".into(), "GitHub".into(), false)], ..site() };
        assert!(!sidebar(&out, &Place::General).contains("/tok/portals/github"));
        assert!(sidebar(&out, &Place::General).contains(r#"href="/tok/portals""#), "the collection itself always shows");
        let here = sidebar(&out, &Place::Portal("github".into()));
        assert!(here.contains(r#"<a class="child on" aria-current="page" href="/tok/portals/github">"#), "{here}");
        assert!(sidebar(&site(), &Place::General).contains("/tok/portals/github"), "signed in shows everywhere");
    }

    #[test]
    fn a_waiting_release_is_named_in_the_sidebar() {
        let html = sidebar(&Site { update: Some("3.1.0".into()), ..site() }, &Place::General);
        assert!(html.contains("Updates <span class=\"badge\">3.1.0</span>"), "{html}");
    }

    const DECLARED: &[Setting] = &[
        Setting { key: "loud", label: "Loud", kind: Kind::Flag { default_on: true }, help: "Makes noise.", group: "Noise", live: true },
        Setting { key: "root", label: "Root", kind: Kind::Text { placeholder: "~/src" }, help: "", group: "Paths", live: true },
        Setting { key: "level", label: "Level", kind: Kind::Choice { options: &[("error", "Errors"), ("info", "All")] }, help: "", group: "Paths", live: false },
        Setting { key: "parts", label: "Parts", kind: Kind::Parts { options: &["API", "Pages"], whole: "All", some: "Some" }, help: "", group: "Parts", live: false },
    ];

    fn values(s: &Setting) -> String {
        match s.key {
            "loud" => "off".into(),
            "root" => "\"><b>".into(),
            "level" => "info".into(),
            "parts" => "Pages".into(),
            _ => String::new(),
        }
    }

    /// Each section is its own form, posting its index to the page it is on, with its own Save.
    #[test]
    fn each_section_is_its_own_form_back_to_its_page() {
        let html = sections("tok", &Place::General, DECLARED, &values, None);
        for i in 0..3 {
            assert!(html.contains(&format!(r#"<section class="block" id="s{i}">"#)), "{html}");
            assert!(html.contains(&format!(r#"<input type="hidden" name="section" value="{i}">"#)));
        }
        assert_eq!(html.matches(r#"method="post" action="/tok/general""#).count(), 3);
        assert_eq!(html.matches(">Save</button>").count(), 3);
        assert!(html.contains("<h2 class=\"section\">Noise</h2>") && html.contains("<h2 class=\"section\">Parts</h2>"));
    }

    /// Every kind draws as what it is, showing what the file holds, and user text is escaped.
    #[test]
    fn each_kind_draws_its_control_with_the_current_value() {
        let html = sections("tok", &Place::General, DECLARED, &values, None);
        assert!(html.contains(r#"<input type="checkbox" name="loud" value="on"> Loud"#), "off is unticked: {html}");
        assert!(html.contains("Makes noise."), "help sits with its control");
        assert!(html.contains(r#"name="root" value="&quot;&gt;&lt;b&gt;" placeholder="~/src""#), "{html}");
        assert!(html.contains(r#"<input type="radio" name="level" value="info" checked> All"#));
        assert!(html.contains(r#"<input type="radio" name="level" value="error"> Errors"#));
        assert!(html.contains(r#"<input type="checkbox" name="parts" value="Pages" checked> Pages"#));
        assert!(html.contains(r#"<input type="checkbox" name="parts" value="API"> API"#));
    }

    /// A radio with nothing in the file, or a value it does not offer, shows its first option ticked:
    /// the default, which is what the code reading it falls back to as well. None ticked would say
    /// "nothing chosen" about a setting that always has an answer.
    #[test]
    fn a_pick_ticks_nothing_until_chosen_and_asks_before_its_risky_value() {
        static PICK: [Setting; 1] = [Setting {
            key: "guard",
            label: "Guard",
            kind: Kind::Pick { options: &[("block", "Block"), ("run", "Run")], confirm: Some(("run", "Really & truly?")) },
            help: "",
            group: "Guard",
            live: true,
        }];
        let unset = sections("tok", &Place::General, &PICK, &|_: &Setting| String::new(), None);
        assert!(!unset.contains("checked"), "{unset}");
        assert!(unset.contains(r#"<fieldset id="field-guard" data-pick>"#), "a fixed anchor to lead to: {unset}");
        assert!(unset.contains(r#"<input type="radio" name="guard" value="run" data-confirm="Really &amp; truly?"> Run"#), "{unset}");
        let chosen = sections("tok", &Place::General, &PICK, &|_: &Setting| "block".into(), None);
        assert!(chosen.contains(r#"<input type="radio" name="guard" value="block" checked> Block"#), "{chosen}");
    }

    /// Picking a value that asks first asks, and a No puts the radios back as they were before any save;
    /// a link to a field scrolls to it and puts the focus in it.
    #[test]
    fn the_script_asks_before_a_risky_pick_and_focuses_a_linked_field() {
        assert!(SITE_SCRIPT.contains("input[data-confirm]") && SITE_SCRIPT.contains("confirm(t.getAttribute('data-confirm'))"));
        assert!(SITE_SCRIPT.contains("stopImmediatePropagation") && SITE_SCRIPT.contains(",true);"), "before the autosave listener");
        assert!(SITE_SCRIPT.contains("location.hash.indexOf('#field-')===0") && SITE_SCRIPT.contains(".focus()"));
    }

    #[test]
    fn an_unset_radio_ticks_its_first_option() {
        for unset in ["", "typo"] {
            let html = sections("tok", &Place::General, DECLARED, &|s: &Setting| if s.key == "level" { unset.into() } else { values(s) }, None);
            assert!(html.contains(r#"<input type="radio" name="level" value="error" checked> Errors"#), "{unset:?}: {html}");
            assert!(html.contains(r#"<input type="radio" name="level" value="info"> All"#), "{unset:?}");
        }
    }

    /// A folder is its text box plus a Browse button the script reveals: without the script the button
    /// could do nothing, so it starts hidden and the box works as before. A folder section keeps its
    /// Save, as text does: picking a folder fills the box, it does not write the file behind your back.
    /// A login list is one comma-separated box, which is all it is without the script, inside a
    /// `data-logins` fieldset the script turns into chips and a type-ahead asking the server.
    /// Its section has a Save button: typing must not save itself.
    #[test]
    fn a_login_list_is_a_text_box_the_script_turns_into_chips() {
        static WHO: [Setting; 1] =
            [Setting { key: "who", label: "Who", kind: Kind::Logins { placeholder: "Add a GitHub login" }, help: "", group: "G", live: true }];
        let html = sections("tok", &Place::General, &WHO, &|_| "app/dependabot, octocat".to_string(), None);
        assert!(html.contains(r#"<fieldset data-logins="who">"#), "{html}");
        assert!(html.contains(r#"name="who" value="app/dependabot, octocat""#), "{html}");
        assert!(!html.contains("data-autosave"), "{html}");
        assert!(SITE_SCRIPT.contains("[data-logins]") && SITE_SCRIPT.contains("'action','people'"));
        assert!(SITE_SCRIPT.contains("if(!q){busy(false);return close();}"), "suggestions from the first letter typed");
        // While GitHub is being asked, a spinner shows at the box's right edge, and only for the
        // latest question: a stale answer must not hide the spinner of the one still on its way.
        assert!(SITE_SCRIPT.contains("spin.className='spin'") && SITE_SCRIPT.contains("busy(true)"));
        assert!(SITE_SCRIPT.contains("if(mine===seq){busy(false);"), "only the latest answer ends the wait");
        assert!(crate::page::STYLESHEET.contains(".who.busy .spin{display:block}"));
        assert!(SITE_SCRIPT.contains("[['near','People you work with'],['bots','Bots'],['everyone','Everyone on GitHub']]"));
        // Each chip links to the account on GitHub, a bot to its App's page, in a new tab.
        assert!(SITE_SCRIPT.contains("function profile(l){return l.slice(0,4)==='app/'?'https://github.com/apps/'+l.slice(4):'https://github.com/'+l;}"));
        assert!(SITE_SCRIPT.contains("a.href=profile(l);a.target='_blank';a.rel='noopener noreferrer';"));
    }

    #[test]
    fn a_folder_is_a_text_box_with_a_browse_button_the_script_reveals() {
        static FOLDERS: [Setting; 1] =
            [Setting { key: "root", label: "Root", kind: Kind::Folder { placeholder: "~/src" }, help: "", group: "G", live: true }];
        let html = sections("tok", &Place::Agents, &FOLDERS, &|_| r"D:\src".to_string(), None);
        assert!(html.contains(r#"<input type="text" name="root" value="D:\src" placeholder="~/src" spellcheck="false">"#), "{html}");
        assert!(html.contains(r#"<button class="small ghost" type="button" data-browse="root" hidden>Browse…</button>"#), "{html}");
        assert!(!html.contains("data-autosave"), "{html}");
        assert!(SITE_SCRIPT.contains("[data-browse]") && SITE_SCRIPT.contains("'action','browse'"));
    }

    /// A setting that is wrong on this machine is marked where you would fix it: the box, its label,
    /// and the reason under it, tied together for a screen reader. The rest are drawn as always.
    #[test]
    fn a_setting_with_a_problem_is_marked_at_its_box() {
        let trouble = |s: &Setting| (s.key == "root").then(|| "that folder does not exist".to_string());
        let html = sections_with("tok", &Place::General, DECLARED, &values, None, &trouble);
        assert!(html.contains(r#"<label class="path bad" id="field-root">"#), "{html}");
        assert!(html.contains(r#"aria-invalid="true" aria-describedby="why-root""#), "{html}");
        assert!(html.contains(r#"<p class="sub why" id="why-root">that folder does not exist</p>"#), "{html}");
        assert_eq!(html.matches("aria-invalid").count(), 1, "only the one at fault");
        assert_eq!(sections("tok", &Place::General, DECLARED, &values, None), sections_with("tok", &Place::General, DECLARED, &values, None, &|_| None));
    }

    #[test]
    fn a_saves_line_shows_under_the_section_it_belongs_to_only() {
        let flash = (1, "Saved.".to_string());
        let html = sections("tok", &Place::General, DECLARED, &values, Some(&flash));
        let s1 = html.find("id=\"s1\"").unwrap();
        let s2 = html.find("id=\"s2\"").unwrap();
        let line = html.find(r#"<span class="save-line" aria-live="polite">Saved.</span>"#).expect("the line is shown");
        assert!(s1 < line && line < s2, "under section 1: {html}");
        assert_eq!(html.matches("Saved.").count(), 1);
    }

    /// The title is where you are, as a trail from Settings: every step a link, except the page itself.
    #[test]
    fn the_title_is_a_breadcrumb_trail_from_settings() {
        let html = layout(&site(), &Place::Portal("github".into()), "GitHub", None, "");
        assert!(html.contains(
            r#"<h1 class="crumbs"><a href="/tok/general">Settings</a><span class="sep" aria-hidden="true">›</span><a href="/tok/portals">Portals</a><span class="sep" aria-hidden="true">›</span><span>GitHub</span></h1>"#
        ), "{html}");
        assert!(html.contains("<title>Settings › Portals › GitHub — GitHoot</title>"), "{html}");
        let html = layout(&site(), &Place::General, "General", None, "");
        assert!(html.contains(r#"<h1 class="crumbs"><a href="/tok/general">Settings</a><span class="sep" aria-hidden="true">›</span><span>General</span></h1>"#), "{html}");
        let html = layout(&site(), &Place::Portal("github".into()), "<GitHub>", None, "");
        assert!(html.contains(r#"<a href="/tok/portals">Portals</a><span class="sep" aria-hidden="true">›</span><span>&lt;GitHub&gt;</span>"#), "escaped: {html}");
    }

    /// In the content column, under what it closes, rather than centred under sidebar and content
    /// together, where it belonged to neither and looked lost. A sentence, like the PR pages' footer:
    /// the owl alone read as a stray link.
    #[test]
    fn a_settings_page_ends_its_content_with_the_owl_and_the_repository() {
        let html = layout(&site(), &Place::General, "General", None, "<p>body</p>");
        assert!(html.contains(concat!(
            "<p>body</p>",
            r#"<footer>Served locally by <a class="owl-link" href="https://github.com/HerrDerb/githoot" rel="noreferrer">"#,
            r#"<img src="/tok/owl.png" alt="" width="14" height="14">GitHoot</a>, to this machine only.</footer>"#,
            "</div></div>\n",
        )), "{html}");
        assert!(html.ends_with("\n</main>\n</body>\n</html>\n"), "{html}");
        assert_eq!(html.matches("<footer>").count(), 1, "{html}");
    }

    /// A page with a word of its own to close on says it in the same one line, before the owl.
    #[test]
    fn a_page_note_shares_the_owl_footer_line() {
        let html = layout_with_note(&site(), &Place::Advanced, "Advanced", None, "<p>body</p>", "Written to <code>config.txt</code>.");
        assert!(html.contains(r#"<footer>Written to <code>config.txt</code>. · Served locally by <a class="owl-link""#), "{html}");
        assert_eq!(html.matches("<footer>").count(), 1, "{html}");
    }

    #[test]
    fn a_page_carries_the_sidebar_and_reloads_only_when_asked() {
        let html = layout(&site(), &Place::Updates, "Updates", None, "<p>body</p>");
        assert!(html.contains("<nav class=\"side\"") && html.contains("<p>body</p>"));
        assert!(!html.contains("http-equiv=\"refresh\""));
        let html = layout(&site(), &Place::Updates, "Updates", Some(1), "");
        assert!(html.contains(r#"<meta http-equiv="refresh" content="1;url=/tok/updates">"#), "{html}");
    }
}
