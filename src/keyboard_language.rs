//! Keyboard language: a VM's keyboard layout follows the Mac's input source. When the Mac
//! switches (ABC to Hebrew, say), every running VM whose `keyboard_language` setting is on gets
//! the matching XKB layout added to its KWin layout list and switched to, within a second.
//!
//! The Mac side reads the current keyboard layout (Text Input Sources, main thread only) when
//! DeskVM starts and on each "selected input source changed" notification. The guest side runs
//! over DeskVM's SSH management channel, so it works on any KWin desktop from the template
//! without a guest update: it rewrites `[Layout]` in `~/.config/kxkbrc` (keeping `Options`,
//! which make ⌘ act as Ctrl), asks KWin to reload it and selects the layout. US English stays
//! in the list so shortcuts keep working. A Mac layout with no XKB equivalent leaves the VMs as
//! they are.
use crate::Config;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

/// An XKB layout and variant (`il`, `ru` + `phonetic`, ...).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    pub(crate) layout: String,
    pub(crate) variant: String,
}

impl Layout {
    fn new(layout: &str, variant: &str) -> Layout {
        Layout { layout: layout.into(), variant: variant.into() }
    }

    fn label(&self) -> String {
        if self.variant.is_empty() { self.layout.clone() } else { format!("{}({})", self.layout, self.variant) }
    }
}

/// XKB allows four layouts in one keymap.
const MAX_LAYOUTS: usize = 4;

/// macOS keyboard layouts (`com.apple.keylayout.NAME`) and their XKB layout and variant. The
/// guest drops a variant its XKB data does not have, and skips a layout it does not have.
const LAYOUTS: &[(&str, &str, &str)] = &[
    ("ABC", "us", ""),
    ("US", "us", ""),
    ("USExtended", "us", ""),
    ("ABC-India", "us", ""),
    ("Australian", "us", ""),
    ("Canadian", "us", ""),
    ("USInternational-PC", "us", "intl"),
    ("Dvorak", "us", "dvorak"),
    ("Dvorak-Left", "us", "dvorak-l"),
    ("Dvorak-Right", "us", "dvorak-r"),
    ("DVORAK-QWERTYCMD", "us", "dvorak"),
    ("Colemak", "us", "colemak"),
    ("British", "gb", "mac"),
    ("British-PC", "gb", ""),
    ("Irish", "ie", ""),
    ("IrishExtended", "ie", ""),
    ("Canadian-CSA", "ca", "multix"),
    ("CanadianFrench-PC", "ca", ""),
    ("Hebrew", "il", ""),
    ("Hebrew-PC", "il", ""),
    ("Hebrew-QWERTY", "il", "phonetic"),
    ("Russian", "ru", "mac"),
    ("RussianWin", "ru", ""),
    ("Russian-Phonetic", "ru", "phonetic"),
    ("Ukrainian", "ua", ""),
    ("Ukrainian-PC", "ua", ""),
    ("Byelorussian", "by", ""),
    ("German", "de", "mac"),
    ("Austrian", "at", "mac"),
    ("SwissGerman", "ch", "de_mac"),
    ("SwissFrench", "ch", "fr_mac"),
    ("French", "fr", "mac"),
    ("French-PC", "fr", ""),
    ("French-numerical", "fr", "mac"),
    ("Belgian", "be", ""),
    ("Spanish", "es", ""),
    ("Spanish-ISO", "es", ""),
    ("Italian", "it", "mac"),
    ("Italian-Pro", "it", ""),
    ("Portuguese", "pt", "mac"),
    ("Brazilian", "br", ""),
    ("Brazilian-ABNT2", "br", ""),
    ("Brazilian-Pro", "br", ""),
    ("Dutch", "nl", "mac"),
    ("Swedish", "se", "mac"),
    ("Swedish-Pro", "se", ""),
    ("Norwegian", "no", "mac"),
    ("NorwegianExtended", "no", ""),
    ("Danish", "dk", "mac"),
    ("Finnish", "fi", "mac"),
    ("FinnishExtended", "fi", ""),
    ("Icelandic", "is", "mac"),
    ("Polish", "pl", ""),
    ("PolishPro", "pl", ""),
    ("Czech", "cz", ""),
    ("Czech-QWERTY", "cz", "qwerty"),
    ("Slovak", "sk", ""),
    ("Slovak-QWERTY", "sk", "qwerty"),
    ("Hungarian", "hu", ""),
    ("Hungarian-QWERTY", "hu", "qwerty"),
    ("Romanian", "ro", ""),
    ("Romanian-Standard", "ro", "std"),
    ("Turkish", "tr", "f"),
    ("Turkish-QWERTY", "tr", ""),
    ("Turkish-QWERTY-PC", "tr", ""),
    ("Greek", "gr", ""),
    ("GreekPolytonic", "gr", "polytonic"),
    ("Bulgarian", "bg", ""),
    ("Bulgarian-Phonetic", "bg", "phonetic"),
    ("Serbian", "rs", ""),
    ("Serbian-Latin", "rs", "latin"),
    ("Croatian", "hr", ""),
    ("Croatian-PC", "hr", ""),
    ("Slovenian", "si", ""),
    ("Lithuanian", "lt", ""),
    ("Latvian", "lv", ""),
    ("Estonian", "ee", ""),
    ("Maltese", "mt", ""),
    ("Arabic", "ara", "mac"),
    ("Arabic-PC", "ara", ""),
    ("Arabic-QWERTY", "ara", "qwerty"),
    ("Persian", "ir", ""),
    ("Persian-ISIRI2901", "ir", ""),
    ("Kurdish-Sorani", "iq", ""),
    ("Thai", "th", "tis"),
    ("Thai-PattaChote", "th", "pat"),
    ("Vietnamese", "vn", ""),
    ("Kazakh", "kz", ""),
    ("Georgian-QWERTY", "ge", ""),
    ("Armenian-HMQWERTY", "am", ""),
    ("Mongolian", "mn", ""),
];

/// The first language of a layout we do not list (ISO 639) and the XKB layout of its country.
const LANGUAGES: &[(&str, &str)] = &[
    ("en", "us"), ("he", "il"), ("iw", "il"), ("ru", "ru"), ("uk", "ua"), ("be", "by"),
    ("de", "de"), ("fr", "fr"), ("es", "es"), ("it", "it"), ("pt", "pt"), ("nl", "nl"),
    ("sv", "se"), ("nb", "no"), ("nn", "no"), ("no", "no"), ("da", "dk"), ("fi", "fi"),
    ("is", "is"), ("pl", "pl"), ("cs", "cz"), ("sk", "sk"), ("hu", "hu"), ("ro", "ro"),
    ("tr", "tr"), ("el", "gr"), ("bg", "bg"), ("sr", "rs"), ("hr", "hr"), ("sl", "si"),
    ("lt", "lt"), ("lv", "lv"), ("et", "ee"), ("mt", "mt"), ("ar", "ara"), ("fa", "ir"),
    ("th", "th"), ("vi", "vn"), ("kk", "kz"), ("ka", "ge"), ("hy", "am"), ("mn", "mn"),
    ("ga", "ie"),
];

/// The XKB layout for a macOS keyboard layout input source: its id first, then its language.
pub(crate) fn xkb_for(source_id: &str, languages: &[String]) -> Option<Layout> {
    // Input methods (Kotoeri, Pinyin) are not layouts: the layout under them is read instead.
    if source_id.starts_with("com.apple.inputmethod.") {
        return None;
    }
    // Apple's own layouts by name; any other (a third-party bundle) by its language.
    if let Some(name) = source_id.strip_prefix("com.apple.keylayout.")
        && let Some((_, layout, variant)) = LAYOUTS.iter().find(|(n, ..)| *n == name)
    {
        return Some(Layout::new(layout, variant));
    }
    let lang = languages.first()?.split(['-', '_']).next()?.to_ascii_lowercase();
    LANGUAGES.iter().find(|(l, _)| *l == lang).map(|(_, layout)| Layout::new(layout, ""))
}

/// Only short names from the tables above reach a guest shell; this keeps it that way.
fn safe(word: &str) -> bool {
    word.len() <= 32 && word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn split_list(value: &str) -> Vec<String> {
    value.split(',').map(|s| s.trim().to_string()).collect()
}

/// The keys DeskVM writes in `[Layout]`.
const LAYOUT_KEYS: [&str; 4] = ["LayoutList", "VariantList", "DisplayNames", "Use"];

/// A line's key without KConfig flags (`LayoutList[$i]=…` is `LayoutList`).
fn key_of(line: &str) -> Option<&str> {
    line.split_once('=').map(|(k, _)| k.split('[').next().unwrap_or("").trim())
}

/// `kxkbrc` with `want` in its `[Layout]` list (US English kept or added first, at most four
/// layouts), the index KWin gives it and the new list. Every other line, including `Options`
/// and `ResetOldOptions`, is kept as it is; display names stay with their layouts. KConfig
/// merges repeated `[Layout]` groups and keeps a key's last value, so the last group is edited
/// and DeskVM's keys leave the others. Running it again on its own output changes nothing.
pub(crate) fn rewrite_kxkbrc(text: &str, want: &Layout) -> (String, usize, Vec<Layout>) {
    let lines: Vec<&str> = text.lines().collect();
    let groups: Vec<(usize, usize)> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.trim() == "[Layout]")
        .map(|(s, _)| (s, lines[s + 1..].iter().position(|l| l.trim_start().starts_with('[')).map_or(lines.len(), |i| s + 1 + i)))
        .collect();
    let value = |key: &str| -> Option<String> {
        groups
            .iter()
            .flat_map(|&(s, e)| lines[s + 1..e].iter())
            .filter(|l| key_of(l) == Some(key))
            .filter_map(|l| l.split_once('=').map(|(_, v)| v.trim().to_string()))
            .last()
    };
    let layouts = value("LayoutList").map(|v| split_list(&v)).unwrap_or_default();
    let variants = value("VariantList").map(|v| split_list(&v)).unwrap_or_default();
    let names = value("DisplayNames").map(|v| split_list(&v));
    let old: Vec<(Layout, String)> = layouts
        .iter()
        .enumerate()
        .filter(|(_, l)| !l.is_empty())
        .map(|(i, l)| {
            let name = names.as_ref().and_then(|n| n.get(i)).cloned().unwrap_or_default();
            (Layout::new(l, variants.get(i).map_or("", |v| v.as_str())), name)
        })
        .collect();
    let mut list: Vec<Layout> = old.iter().map(|(l, _)| l.clone()).collect();
    if !list.iter().any(|l| l.layout == "us") {
        list.insert(0, Layout::new("us", ""));
    }
    if !list.contains(want) {
        list.push(want.clone());
    }
    while list.len() > MAX_LAYOUTS {
        // Drop another language first, then an extra US variant; never `want` or the first US.
        let first_us = list.iter().position(|l| l.layout == "us");
        let drop = list
            .iter()
            .position(|l| l.layout != "us" && l != want)
            .or_else(|| (0..list.len()).find(|&i| &list[i] != want && Some(i) != first_us))
            .unwrap_or(list.len() - 1);
        list.remove(drop);
    }
    let index = list.iter().position(|l| l == want).unwrap_or(0);
    let join = |f: &dyn Fn(&Layout) -> String| list.iter().map(f).collect::<Vec<_>>().join(",");
    let mut set: Vec<(&str, String)> = vec![("LayoutList", join(&|l| l.layout.clone())), ("Use", "true".into()), ("VariantList", join(&|l| l.variant.clone()))];
    if names.is_some() {
        set.push(("DisplayNames", join(&|l| old.iter().find(|(o, _)| o == l).map(|(_, n)| n.clone()).unwrap_or_default())));
    }
    let mut out: Vec<String> = Vec::new();
    match groups.last().copied() {
        Some((ls, le)) => {
            let mut header = 0;
            for (i, l) in lines.iter().enumerate() {
                let group = groups.iter().find(|&&(s, e)| i > s && i < e).copied();
                let ours = key_of(l).is_some_and(|k| LAYOUT_KEYS.contains(&k));
                match group {
                    Some(g) if ours => {
                        // In the last group the first of each key becomes the new value; repeats
                        // and the keys in earlier groups go.
                        if g == (ls, le)
                            && let Some(at) = set.iter().position(|(k, _)| Some(*k) == key_of(l))
                        {
                            let (k, v) = set.remove(at);
                            out.push(format!("{k}={v}"));
                        }
                    }
                    _ => out.push(l.to_string()),
                }
                if i == ls {
                    header = out.len() - 1;
                }
                if i + 1 == le {
                    // New keys go after the group's last setting, before any blank lines.
                    let mut at = out.len();
                    while at > header + 1 && out[at - 1].trim().is_empty() {
                        at -= 1;
                    }
                    for (k, v) in set.drain(..) {
                        out.insert(at, format!("{k}={v}"));
                        at += 1;
                    }
                }
            }
        }
        None => {
            out.extend(lines.iter().map(|l| l.to_string()));
            if out.last().is_some_and(|l| !l.trim().is_empty()) {
                out.push(String::new());
            }
            out.push("[Layout]".into());
            out.extend(set.into_iter().map(|(k, v)| format!("{k}={v}")));
        }
    }
    (out.join("\n") + "\n", index, list)
}

// ------------------------------------------------------------------ the guest

const ENV: &str = r#"export XDG_RUNTIME_DIR="/run/user/$(id -u)"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
"#;

/// What the guest has: its kxkbrc, and whether its XKB data has the layout and variant.
fn read_script(want: &Layout) -> String {
    let (l, v) = (&want.layout, &want.variant);
    format!(
        r#"{ENV}pgrep -x -u "$(id -u)" kwin_wayland >/dev/null || {{ echo nokwin; exit 0; }}
f=/usr/share/X11/xkb/symbols/{l}
test -f "$f" || {{ echo nolayout; exit 0; }}
if [ -n '{v}' ] && ! grep -q 'xkb_symbols "{v}"' "$f"; then echo novariant; fi
echo "sum $(cat ~/.config/kxkbrc 2>/dev/null | sha256sum | cut -c1-64)"
echo '--kxkbrc'
cat ~/.config/kxkbrc 2>/dev/null || true
"#
    )
}

/// Write kxkbrc if it changed and have KWin reload it; wait for KWin's new layout list (its
/// entries are `(layout, display name, long name)`, matched layout by layout) and select the
/// layout. One update at a time (a lock in ~/.config), finished within the Mac's 10-second
/// wait. `sum` is the SHA-256 of the file DeskVM read: if the file changed since, nothing is
/// written and the update is tried again later. The file is replaced in one step (a new file
/// renamed over it, through a symlink to its target, so a symlinked kxkbrc stays one). If
/// KWin cannot load the new list, the previous file comes back, unless something else wrote
/// the file meanwhile.
fn apply_script(text: &str, sum: &str, index: usize, list: &[Layout]) -> String {
    let count = list.len();
    let pattern = format!("'a(sss) {count} '{}*", list.iter().map(|l| format!("'\"{}\" '", l.layout)).collect::<Vec<_>>().join("*"));
    format!(
        r#"{ENV}mkdir -p ~/.config
cd ~/.config
exec 9>.deskvm-kxkbrc.lock
flock -w 2 9 || {{ echo "another keyboard update is running" >&2; exit 1; }}
if [ -L kxkbrc ]; then
  target=$(readlink -f kxkbrc) || {{ echo "kxkbrc links into a folder that does not exist" >&2; exit 1; }}
else
  target=$PWD/kxkbrc
fi
dir=$(dirname "$target")
end=$((SECONDS + 5))
ours=$(mktemp "$dir/.deskvm-kxkbrc.XXXXXX") || exit 1
tmp= before=
trap 'rm -f "$ours" ${{tmp:+"$tmp"}} ${{before:+"$before"}}' EXIT
cat > "$ours" <<'DESKVM_KXKBRC' || exit 1
{text}DESKVM_KXKBRC
changed=0
if ! cmp -s "$target" "$ours"; then
  if [ -e "$target" ]; then before=$(mktemp "$dir/.deskvm-kxkbrc-before.XXXXXX") && cp -p "$target" "$before" || exit 1; fi
  tmp=$(mktemp "$dir/.deskvm-kxkbrc-new.XXXXXX") && cp "$ours" "$tmp" || exit 1
  if [ -e "$target" ]; then chmod --reference="$target" "$tmp"; else chmod 600 "$tmp"; fi
  # Last look, right before the rename: the file must still be the one DeskVM read.
  [ "$(cat "$target" 2>/dev/null | sha256sum | cut -c1-64)" = "{sum}" ] || {{ echo "kxkbrc changed while DeskVM was reading it" >&2; exit 1; }}
  mv -f "$tmp" "$target" && tmp= || exit 1
  changed=1
fi
if [ {count} -lt 2 ]; then
  [ $changed = 0 ] || busctl --user emit /Layouts org.kde.keyboard reloadConfig
  exit 0
fi
loaded() {{
  case "$(busctl --user --timeout=1 call org.kde.keyboard /Layouts org.kde.KeyboardLayouts getLayoutsList 2>/dev/null)" in
    {pattern}) return 0 ;;
  esac
  return 1
}}
if [ $changed = 1 ] || ! loaded; then
  busctl --user emit /Layouts org.kde.keyboard reloadConfig
  until loaded; do
    if [ $SECONDS -ge $end ]; then
      if [ $changed = 1 ] && cmp -s "$target" "$ours"; then
        if [ -z "$before" ]; then
          rm -f "$target"
        elif ! mv -f "$before" "$target"; then
          echo "could not put kxkbrc back; the previous one is kept as $before" >&2
        fi
        before=
        busctl --user emit /Layouts org.kde.keyboard reloadConfig
      fi
      echo "KWin did not load the new layout list" >&2
      exit 1
    fi
    sleep 0.05
  done
fi
busctl --user --timeout=2 call org.kde.keyboard /Layouts org.kde.KeyboardLayouts setLayout u {index} >/dev/null
"#
    )
}

enum Outcome {
    Applied,
    /// Nothing to do on this VM now (no KWin session yet, no such layout); try again later.
    Skipped(String),
}

fn apply(cfg: &Config, want: &Layout) -> Result<Outcome, String> {
    if !safe(&want.layout) || !(want.variant.is_empty() || safe(&want.variant)) {
        return Err(format!("unexpected layout name {}", want.label()));
    }
    let out = crate::ops::ssh_run(cfg, &read_script(want), Duration::from_secs(8))?;
    let (head, file) = out.split_once("--kxkbrc\n").unwrap_or((&out, ""));
    if head.lines().any(|l| l == "nokwin") {
        return Ok(Outcome::Skipped("no KWin session".into()));
    }
    if head.lines().any(|l| l == "nolayout") {
        return Ok(Outcome::Skipped(format!("the guest has no XKB layout {}", want.layout)));
    }
    let sum = head.lines().find_map(|l| l.strip_prefix("sum ")).unwrap_or("");
    if !out.contains("--kxkbrc\n") || sum.len() != 64 || !sum.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("the guest did not send its kxkbrc".into());
    }
    let mut want = want.clone();
    if head.lines().any(|l| l == "novariant") {
        want.variant.clear();
    }
    let (text, index, list) = rewrite_kxkbrc(file, &want);
    if text.contains("DESKVM_KXKBRC") {
        return Err("kxkbrc contains the script's delimiter".into());
    }
    crate::ops::ssh_run(cfg, &apply_script(&text, sum, index, &list), Duration::from_secs(10))?;
    Ok(Outcome::Applied)
}

// ------------------------------------------------------------------ state and threads

/// The Mac's layout as XKB; None while the Mac uses a layout without one.
static WANTED: Mutex<Option<Layout>> = Mutex::new(None);
/// What each VM was given last, and the KWin session it was given to.
static APPLIED: Mutex<BTreeMap<String, (Layout, String)>> = Mutex::new(BTreeMap::new());
/// A layout a VM could not take (no session yet, an error), in which KWin session, when to
/// try again and how many times it failed: each failure doubles the wait, up to ten minutes,
/// so a guest without KWin is not asked every few seconds forever. Another layout or a new
/// session is tried at once.
static LATER: Mutex<BTreeMap<String, (Instant, Layout, String, u32)>> = Mutex::new(BTreeMap::new());
/// VMs with an update running. Updates run on their own thread, one per VM at a time, so
/// neither the monitor nor other VMs wait for a slow guest.
static BUSY: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
static KICK: OnceLock<mpsc::Sender<()>> = OnceLock::new();

fn up_to_date(name: &str, want: &Layout, session: &str) -> bool {
    APPLIED.lock().unwrap().get(name).is_some_and(|(l, s)| l == want && s == session)
        || LATER.lock().unwrap().get(name).is_some_and(|(t, l, s, _)| l == want && s == session && Instant::now() < *t)
}

/// Bring `cfg`'s VM to the Mac's layout if its setting is on and it does not have it yet.
/// `session` names the guest's desktop session (it changes when KWin restarts); the monitor
/// calls this after each successful look at the guest. Returns at once: the update runs on
/// its own thread.
pub(crate) fn sync(cfg: &Config, session: &str) {
    if !cfg.supports_apps() || !crate::integrations::effective(cfg).keyboard_language {
        forget(&cfg.name);
        return;
    }
    let Some(want) = WANTED.lock().unwrap().clone() else { return };
    if up_to_date(&cfg.name, &want, session) || !BUSY.lock().unwrap().insert(cfg.name.clone()) {
        return;
    }
    let (cfg, session) = (cfg.clone(), session.to_string());
    std::thread::spawn(move || {
        let mut want = want;
        loop {
            match apply(&cfg, &want) {
                Ok(Outcome::Applied) => {
                    LATER.lock().unwrap().remove(&cfg.name);
                    APPLIED.lock().unwrap().insert(cfg.name.clone(), (want.clone(), session.clone()));
                    crate::vm_log(&cfg, &format!("Keyboard layout: {} (follows the Mac)", want.label()));
                }
                Ok(Outcome::Skipped(why)) => later(&cfg, &want, &session, &why),
                Err(e) => later(&cfg, &want, &session, &e),
            }
            // The Mac changed again meanwhile: follow it now rather than at the next round.
            match WANTED.lock().unwrap().clone() {
                Some(next) if next != want && !up_to_date(&cfg.name, &next, &session) => want = next,
                _ => break,
            }
        }
        BUSY.lock().unwrap().remove(&cfg.name);
    });
}

fn later(cfg: &Config, want: &Layout, session: &str, why: &str) {
    let mut later = LATER.lock().unwrap();
    let tries = later.get(&cfg.name).filter(|(_, l, s, _)| l == want && s == session).map_or(0, |x| x.3) + 1;
    let wait = Duration::from_secs((20u64 << (tries - 1).min(5)).min(600));
    later.insert(cfg.name.clone(), (Instant::now() + wait, want.clone(), session.to_string(), tries));
    drop(later);
    note_once(cfg, &format!("Keyboard layout {} not set: {why}", want.label()));
}

fn note_once(cfg: &Config, line: &str) {
    static SAID: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    if SAID.lock().unwrap().insert(format!("{}\t{line}", cfg.name)) {
        crate::vm_log(cfg, line);
    }
}

/// The VM stopped or its guest went away: give it the layout again when it is back.
pub(crate) fn forget(name: &str) {
    APPLIED.lock().unwrap().remove(name);
    LATER.lock().unwrap().remove(name);
}

// ------------------------------------------------------------------ the Mac

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut c_void;
    fn TISGetInputSourceProperty(source: *mut c_void, key: *const c_void) -> *const c_void;
    static kTISPropertyInputSourceID: *const c_void;
    static kTISPropertyInputSourceLanguages: *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *const c_void);
}

/// The id and languages of the keyboard layout the Mac types with now (for an input method
/// such as Pinyin, the layout under it). Text Input Sources wants the main thread.
fn current_source(_mtm: objc2::MainThreadMarker) -> Option<(String, Vec<String>)> {
    use objc2_foundation::{NSArray, NSString};
    unsafe {
        let source = TISCopyCurrentKeyboardLayoutInputSource();
        if source.is_null() {
            return None;
        }
        let id = TISGetInputSourceProperty(source, kTISPropertyInputSourceID) as *const NSString;
        let langs = TISGetInputSourceProperty(source, kTISPropertyInputSourceLanguages) as *const NSArray<NSString>;
        let id = (!id.is_null()).then(|| (*id).to_string());
        let mut languages = Vec::new();
        if !langs.is_null() {
            let langs = &*langs;
            for i in 0..langs.count() {
                languages.push(langs.objectAtIndex(i).to_string());
            }
        }
        CFRelease(source);
        id.map(|id| (id, languages))
    }
}

/// Read the Mac's layout now; on a change, update the VMs (after a quarter second, so a quick
/// run of changes is one update).
fn refresh(mtm: objc2::MainThreadMarker) {
    let Some((id, languages)) = current_source(mtm) else { return };
    let want = xkb_for(&id, &languages);
    if want.is_none() {
        static SAID: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
        if SAID.lock().unwrap().insert(id.clone()) {
            eprintln!("Keyboard language: no XKB layout for the Mac's {id}; the VMs keep theirs.");
        }
    }
    let mut wanted = WANTED.lock().unwrap();
    if *wanted != want {
        if let Some(w) = &want {
            eprintln!("Keyboard language: the Mac types with {id}; VMs get {}", w.label());
        }
        *wanted = want;
        if let Some(kick) = KICK.get() {
            let _ = kick.send(());
        }
    }
}

/// Start following the Mac's input source (GUI process, main thread).
pub(crate) fn start(mtm: objc2::MainThreadMarker) {
    use block2::RcBlock;
    use objc2_foundation::{NSDistributedNotificationCenter, NSNotification, NSOperationQueue, NSString};
    use std::ptr::NonNull;
    let (tx, rx) = mpsc::channel::<()>();
    if KICK.set(tx).is_err() {
        return;
    }
    std::thread::Builder::new()
        .name("keyboard-language".into())
        .spawn(move || {
            while rx.recv().is_ok() {
                loop {
                    match rx.recv_timeout(Duration::from_millis(250)) {
                        Ok(()) => continue,
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
                // Only guests the monitor has looked at successfully (not installing, not
                // settling, reachable); the monitor brings the others along when it can.
                for name in crate::ops::watched() {
                    let Some(info) = crate::ops::guest_info(&name) else { continue };
                    if let Ok(cfg) = Config::load(&name) {
                        sync(&cfg, info.session());
                    }
                }
            }
        })
        .ok();
    refresh(mtm);
    let block = RcBlock::new(move |_n: NonNull<NSNotification>| {
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            refresh(mtm);
        }
    });
    let center = NSDistributedNotificationCenter::defaultCenter();
    let name = NSString::from_str("com.apple.Carbon.TISNotifySelectedKeyboardInputSourceChanged");
    let observer = unsafe {
        center.addObserverForName_object_queue_usingBlock(Some(&name), None, Some(&NSOperationQueue::mainQueue()), &block)
    };
    // Observes for the life of the app.
    std::mem::forget(observer);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(layout: &str, variant: &str) -> Layout {
        Layout::new(layout, variant)
    }

    #[test]
    #[ignore]
    /// For a check on a real guest: DESKVM_KXKBRC_IN=<file> DESKVM_KXKBRC_SUM=<its sha256>
    /// DESKVM_LAYOUT=il prints the apply script for that kxkbrc (empty file = none) to stdout.
    fn print_apply_script() {
        let text = std::fs::read_to_string(std::env::var("DESKVM_KXKBRC_IN").unwrap()).unwrap();
        let want = Layout::new(&std::env::var("DESKVM_LAYOUT").unwrap(), "");
        let (new, index, list) = rewrite_kxkbrc(&text, &want);
        print!("{}", apply_script(&new, &std::env::var("DESKVM_KXKBRC_SUM").unwrap(), index, &list));
    }

    #[test]
    fn mac_layouts_map_to_xkb() {
        assert_eq!(xkb_for("com.apple.keylayout.ABC", &[]), Some(l("us", "")));
        assert_eq!(xkb_for("com.apple.keylayout.Hebrew", &["he".into()]), Some(l("il", "")));
        assert_eq!(xkb_for("com.apple.keylayout.Hebrew-QWERTY", &[]), Some(l("il", "phonetic")));
        assert_eq!(xkb_for("com.apple.keylayout.Russian-Phonetic", &[]), Some(l("ru", "phonetic")));
        assert_eq!(xkb_for("com.apple.keylayout.German", &[]), Some(l("de", "mac")));
        assert_eq!(xkb_for("com.apple.keylayout.Arabic", &[]), Some(l("ara", "mac")));
        // Not in the table: its first language decides.
        assert_eq!(xkb_for("com.apple.keylayout.Hebrew-Something", &["he".into()]), Some(l("il", "")));
        assert_eq!(xkb_for("com.apple.keylayout.NewOne", &["pt-BR".into()]), Some(l("pt", "")));
        // Nothing known: the VMs keep their layout.
        assert_eq!(xkb_for("com.apple.keylayout.Unknown", &["xx".into()]), None);
        assert_eq!(xkb_for("com.apple.keylayout.Unknown", &[]), None);
        assert_eq!(xkb_for("com.apple.inputmethod.Kotoeri", &["ja".into()]), None);
        // A third-party layout bundle: its language decides.
        assert_eq!(xkb_for("org.unknown.keylayout.MyHebrew", &["he".into()]), Some(l("il", "")));
    }

    #[test]
    fn every_table_name_is_safe_for_the_guest_shell() {
        for (_, layout, variant) in LAYOUTS {
            assert!(safe(layout) && (variant.is_empty() || safe(variant)), "{layout}({variant})");
        }
        for (_, layout) in LANGUAGES {
            assert!(safe(layout));
        }
        assert!(!safe("us'; rm -rf ~"));
    }

    const TEMPLATE: &str = "# Mac keyboards: Command acts as Ctrl.\n[Layout]\nOptions=ctrl:swap_lwin_lctl,ctrl:swap_rwin_rctl\nResetOldOptions=true\n";

    #[test]
    fn a_new_file_gets_us_and_the_layout() {
        let (text, index, _) = rewrite_kxkbrc("", &l("il", ""));
        assert_eq!(text, "[Layout]\nLayoutList=us,il\nUse=true\nVariantList=,\n");
        assert_eq!(index, 1);
        let (text, index, _) = rewrite_kxkbrc("", &l("us", ""));
        assert_eq!(text, "[Layout]\nLayoutList=us\nUse=true\nVariantList=\n");
        assert_eq!(index, 0);
    }

    #[test]
    fn options_and_other_lines_are_kept() {
        let input = format!("[General]\nFoo=1\n\n{TEMPLATE}LayoutList=us\nVariantList=\n\n[Other]\nBar=2\n");
        let (text, index, _) = rewrite_kxkbrc(&input, &l("ru", "phonetic"));
        assert_eq!(index, 1);
        assert!(text.contains("Options=ctrl:swap_lwin_lctl,ctrl:swap_rwin_rctl\n"));
        assert!(text.contains("ResetOldOptions=true\n"));
        assert!(text.contains("LayoutList=us,ru\n"));
        assert!(text.contains("VariantList=,phonetic\n"));
        assert!(text.contains("Use=true\n"));
        assert!(text.starts_with("[General]\nFoo=1\n\n# Mac keyboards"));
        assert!(text.ends_with("\n[Other]\nBar=2\n"));
        // New keys stay inside [Layout].
        let layout = &text[text.find("[Layout]").unwrap()..text.find("[Other]").unwrap()];
        assert!(layout.contains("Use=true"));
    }

    #[test]
    fn rewriting_again_changes_nothing() {
        for input in ["", TEMPLATE, "[Layout]\nLayoutList=de,us\nVariantList=mac,\nDisplayNames=DE\nOptions=x\n"] {
            for want in [l("il", ""), l("us", ""), l("de", "mac")] {
                let (once, i1, n1) = rewrite_kxkbrc(input, &want);
                let (twice, i2, n2) = rewrite_kxkbrc(&once, &want);
                assert_eq!(once, twice, "{input:?} {want:?}");
                assert_eq!((i1, n1), (i2, n2));
            }
        }
    }

    #[test]
    fn existing_layouts_keep_their_order_and_us_is_added() {
        let (text, index, _) = rewrite_kxkbrc("[Layout]\nLayoutList=de\nVariantList=mac\nDisplayNames=DE\nOptions=x\n", &l("il", ""));
        assert!(text.contains("LayoutList=us,de,il\n"), "{text}");
        assert!(text.contains("VariantList=,mac,\n"));
        // Display names stay with their layouts.
        assert!(text.contains("DisplayNames=,DE,\n"), "{text}");
        assert!(text.contains("Options=x\n"));
        assert_eq!(index, 2);
        // Already there: selected, not added again.
        let (text, index, _) = rewrite_kxkbrc("[Layout]\nLayoutList=us,il\nVariantList=,\n", &l("il", ""));
        assert!(text.contains("LayoutList=us,il\n"));
        assert_eq!(index, 1);
    }

    #[test]
    fn display_names_follow_their_layouts() {
        let (text, ..) = rewrite_kxkbrc("[Layout]\nLayoutList=us,de,fr,es\nVariantList=,,,\nDisplayNames=US,DE,FR,ES\n", &l("il", ""));
        assert!(text.contains("LayoutList=us,fr,es,il\n"), "{text}");
        assert!(text.contains("DisplayNames=US,FR,ES,\n"), "{text}");
    }

    #[test]
    fn four_us_variants_keep_the_wanted_layout() {
        let (text, index, list) = rewrite_kxkbrc("[Layout]\nLayoutList=us,us,us,us\nVariantList=,intl,dvorak,colemak\n", &l("il", ""));
        assert_eq!(list.len(), 4);
        assert_eq!(list[index], l("il", ""));
        assert!(text.contains("LayoutList=us,us,us,il\n"), "{text}");
        let (_, index, list) = rewrite_kxkbrc("[Layout]\nLayoutList=us,us,us,us\nVariantList=,intl,dvorak,colemak\n", &l("us", "colemak"));
        assert_eq!(list[index], l("us", "colemak"));
    }

    #[test]
    fn repeated_groups_and_flagged_keys_leave_one_value() {
        let input = "[Layout]\nLayoutList=de\nOptions=x\n\n[Other]\nA=1\n\n[Layout]\nLayoutList[$i]=fr\nLayoutList=ru\nVariantList=,\n";
        let (text, _, list) = rewrite_kxkbrc(input, &l("il", ""));
        // KConfig keeps the last value: the last group is edited, the earlier loses our keys.
        assert_eq!(list, vec![l("us", ""), l("ru", ""), l("il", "")]);
        assert_eq!(text.matches("LayoutList").count(), 1, "{text}");
        assert!(text.contains("Options=x\n") && text.contains("[Other]\nA=1\n"), "{text}");
        assert!(text.ends_with("[Layout]\nLayoutList=us,ru,il\nVariantList=,,\nUse=true\n"), "{text}");
        let (again, ..) = rewrite_kxkbrc(&text, &l("il", ""));
        assert_eq!(again, text);
    }

    #[test]
    fn the_guest_script_checks_every_layout_and_cannot_run_twice() {
        let (text, index, list) = rewrite_kxkbrc(TEMPLATE, &l("il", ""));
        let script = apply_script(&text, &"0".repeat(64), index, &list);
        assert!(script.contains(r#"'a(sss) 2 ''"us" '*'"il" '*)"#), "{script}");
        assert!(script.contains("flock -w 2 9") && script.contains(&format!("= \"{}\" ]", "0".repeat(64))));
        // Replaced in one step, through a symlink to its target.
        assert!(script.contains("readlink -f kxkbrc") && script.contains("mv -f \"$tmp\" \"$target\""));
        // The saved file comes back by a rename, never a copy that could fail halfway.
        assert!(script.contains("mv -f \"$before\" \"$target\""));
    }

    #[test]
    fn at_most_four_layouts_and_us_stays() {
        let (text, index, _) = rewrite_kxkbrc("[Layout]\nLayoutList=us,il,ru,de\nVariantList=,,,\n", &l("fr", ""));
        assert!(text.contains("LayoutList=us,ru,de,fr\n"), "{text}");
        assert_eq!(index, 3);
    }
}
