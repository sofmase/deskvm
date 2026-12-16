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
    let name = source_id.strip_prefix("com.apple.keylayout.")?;
    if let Some((_, layout, variant)) = LAYOUTS.iter().find(|(n, ..)| *n == name) {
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

/// `kxkbrc` with `want` in its `[Layout]` list (US English kept or added first, at most four
/// layouts), the index KWin gives it and the number of layouts. Every other line, including
/// `Options` and `ResetOldOptions`, is kept as it is. Running it again on its own output
/// changes nothing.
pub(crate) fn rewrite_kxkbrc(text: &str, want: &Layout) -> (String, usize, usize) {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.iter().position(|l| l.trim() == "[Layout]");
    let end = start.map(|s| {
        lines[s + 1..].iter().position(|l| l.trim_start().starts_with('[')).map_or(lines.len(), |i| s + 1 + i)
    });
    let value = |key: &str| -> Option<String> {
        let (s, e) = (start?, end?);
        lines[s + 1..e].iter().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == key).then(|| v.trim().to_string())
        })
    };
    let layouts = value("LayoutList").map(|v| split_list(&v)).unwrap_or_default();
    let mut variants = value("VariantList").map(|v| split_list(&v)).unwrap_or_default();
    variants.resize(layouts.len(), String::new());
    let mut list: Vec<Layout> = layouts
        .iter()
        .zip(&variants)
        .filter(|(l, _)| !l.is_empty())
        .map(|(l, v)| Layout::new(l, v))
        .collect();
    if !list.iter().any(|l| l.layout == "us") {
        list.insert(0, Layout::new("us", ""));
    }
    if !list.contains(want) {
        list.push(want.clone());
    }
    while list.len() > MAX_LAYOUTS {
        let drop = list.iter().position(|l| l.layout != "us" && l != want).unwrap_or(list.len() - 1);
        list.remove(drop);
    }
    let index = list.iter().position(|l| l == want).unwrap_or(0);
    let count = list.len();
    let layout_list = list.iter().map(|l| l.layout.as_str()).collect::<Vec<_>>().join(",");
    let variant_list = list.iter().map(|l| l.variant.as_str()).collect::<Vec<_>>().join(",");
    let mut set: Vec<(&str, String)> = vec![("LayoutList", layout_list), ("Use", "true".into()), ("VariantList", variant_list)];
    // Display names are per layout; a list of another length would label the wrong ones.
    if value("DisplayNames").is_some_and(|v| split_list(&v).len() != list.len()) {
        set.push(("DisplayNames", ",".repeat(list.len() - 1)));
    }
    let mut out: Vec<String> = Vec::new();
    match (start, end) {
        (Some(s), Some(e)) => {
            out.extend(lines[..=s].iter().map(|l| l.to_string()));
            for l in &lines[s + 1..e] {
                let key = l.split_once('=').map(|(k, _)| k.trim());
                match set.iter().position(|(k, _)| Some(*k) == key) {
                    Some(i) => {
                        let (k, v) = set.remove(i);
                        out.push(format!("{k}={v}"));
                    }
                    None => out.push(l.to_string()),
                }
            }
            // New keys go after the group's last setting, before any blank lines.
            let mut at = out.len();
            while at > s + 1 && out[at - 1].trim().is_empty() {
                at -= 1;
            }
            for (k, v) in set {
                out.insert(at, format!("{k}={v}"));
                at += 1;
            }
            out.extend(lines[e..].iter().map(|l| l.to_string()));
        }
        _ => {
            out.extend(lines.iter().map(|l| l.to_string()));
            if out.last().is_some_and(|l| !l.trim().is_empty()) {
                out.push(String::new());
            }
            out.push("[Layout]".into());
            out.extend(set.into_iter().map(|(k, v)| format!("{k}={v}")));
        }
    }
    (out.join("\n") + "\n", index, count)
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
echo '--kxkbrc'
cat ~/.config/kxkbrc 2>/dev/null
"#
    )
}

/// Write kxkbrc if it changed and have KWin reload it; wait for KWin's new layout list (its
/// entries are `(layout, display name, long name)`) and select the layout. If KWin cannot load
/// the new list, the previous file comes back.
fn apply_script(text: &str, index: usize, count: usize, want: &Layout) -> String {
    let l = &want.layout;
    format!(
        r#"{ENV}mkdir -p ~/.config
cd ~/.config
changed=0
if ! cmp -s kxkbrc - <<'DESKVM_KXKBRC'
{text}DESKVM_KXKBRC
then
  if [ -f kxkbrc ]; then cp kxkbrc kxkbrc.deskvm-before; else rm -f kxkbrc.deskvm-before; fi
  cat > kxkbrc.deskvm <<'DESKVM_KXKBRC'
{text}DESKVM_KXKBRC
  mv kxkbrc.deskvm kxkbrc
  busctl --user emit /Layouts org.kde.keyboard reloadConfig
  changed=1
fi
[ {count} -ge 2 ] || exit 0
for i in $(seq 40); do
  list=$(busctl --user --timeout=1 call org.kde.keyboard /Layouts org.kde.KeyboardLayouts getLayoutsList 2>/dev/null)
  case "$list" in "a(sss) {count} "*'"{l}" "'*) break ;; esac
  sleep 0.05
done
case "$list" in
  "a(sss) {count} "*'"{l}" "'*) ;;
  *)
    if [ $changed = 1 ]; then
      if [ -f kxkbrc.deskvm-before ]; then mv kxkbrc.deskvm-before kxkbrc; else rm -f kxkbrc; fi
      busctl --user emit /Layouts org.kde.keyboard reloadConfig
    fi
    echo "KWin did not load the new layout list ($list)" >&2
    exit 1 ;;
esac
rm -f kxkbrc.deskvm-before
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
    let mut want = want.clone();
    if head.lines().any(|l| l == "novariant") {
        want.variant.clear();
    }
    let (text, index, count) = rewrite_kxkbrc(file, &want);
    if text.contains("DESKVM_KXKBRC") {
        return Err("kxkbrc contains the script's delimiter".into());
    }
    crate::ops::ssh_run(cfg, &apply_script(&text, index, count, &want), Duration::from_secs(10))?;
    Ok(Outcome::Applied)
}

// ------------------------------------------------------------------ state and threads

/// The Mac's layout as XKB; None while the Mac uses a layout without one.
static WANTED: Mutex<Option<Layout>> = Mutex::new(None);
/// What each VM was given last, and the KWin session it was given to.
static APPLIED: Mutex<BTreeMap<String, (Layout, String)>> = Mutex::new(BTreeMap::new());
/// A layout a VM could not take (no session yet, an error) and when to try it again, so the
/// monitor does not retry every few seconds. Another layout is tried at once.
static LATER: Mutex<BTreeMap<String, (Instant, Layout)>> = Mutex::new(BTreeMap::new());
/// One guest update at a time: the monitor and the change worker can both call `sync`.
static APPLYING: Mutex<()> = Mutex::new(());
static KICK: OnceLock<mpsc::Sender<()>> = OnceLock::new();

/// Bring `cfg`'s VM to the Mac's layout if its setting is on and it does not have it yet.
/// `session` names the guest's desktop session (it changes when KWin restarts); the monitor
/// calls this after each successful look at the guest.
pub(crate) fn sync(cfg: &Config, session: &str) {
    if !cfg.supports_apps() || !crate::integrations::effective(cfg).keyboard_language {
        forget(&cfg.name);
        return;
    }
    let Some(want) = WANTED.lock().unwrap().clone() else { return };
    let _one = APPLYING.lock().unwrap();
    if APPLIED.lock().unwrap().get(&cfg.name) == Some(&(want.clone(), session.to_string())) {
        return;
    }
    if LATER.lock().unwrap().get(&cfg.name).is_some_and(|(t, l)| *l == want && Instant::now() < *t) {
        return;
    }
    match apply(cfg, &want) {
        Ok(Outcome::Applied) => {
            LATER.lock().unwrap().remove(&cfg.name);
            APPLIED.lock().unwrap().insert(cfg.name.clone(), (want.clone(), session.to_string()));
            crate::vm_log(cfg, &format!("Keyboard layout: {} (follows the Mac)", want.label()));
        }
        Ok(Outcome::Skipped(why)) => {
            LATER.lock().unwrap().insert(cfg.name.clone(), (Instant::now() + Duration::from_secs(20), want.clone()));
            note_once(cfg, &format!("Keyboard layout {} not set: {why}", want.label()));
        }
        Err(e) => {
            LATER.lock().unwrap().insert(cfg.name.clone(), (Instant::now() + Duration::from_secs(20), want.clone()));
            note_once(cfg, &format!("Keyboard layout {} not set: {e}", want.label()));
        }
    }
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
                for name in crate::ops::watched() {
                    let session = crate::ops::guest_info(&name).map(|i| i.session().to_string()).unwrap_or_default();
                    if let Ok(cfg) = Config::load(&name) {
                        sync(&cfg, &session);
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
    /// For a check on a real guest: DESKVM_KXKBRC_IN=<file> DESKVM_LAYOUT=il prints the apply
    /// script for that kxkbrc (empty file = none) to stdout.
    fn print_apply_script() {
        let text = std::fs::read_to_string(std::env::var("DESKVM_KXKBRC_IN").unwrap()).unwrap();
        let want = Layout::new(&std::env::var("DESKVM_LAYOUT").unwrap(), "");
        let (new, index, count) = rewrite_kxkbrc(&text, &want);
        print!("{}", apply_script(&new, index, count, &want));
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
        assert!(text.contains("DisplayNames=,,\n"));
        assert!(text.contains("Options=x\n"));
        assert_eq!(index, 2);
        // Already there: selected, not added again.
        let (text, index, _) = rewrite_kxkbrc("[Layout]\nLayoutList=us,il\nVariantList=,\n", &l("il", ""));
        assert!(text.contains("LayoutList=us,il\n"));
        assert_eq!(index, 1);
    }

    #[test]
    fn at_most_four_layouts_and_us_stays() {
        let (text, index, _) = rewrite_kxkbrc("[Layout]\nLayoutList=us,il,ru,de\nVariantList=,,,\n", &l("fr", ""));
        assert!(text.contains("LayoutList=us,ru,de,fr\n"), "{text}");
        assert_eq!(index, 3);
    }
}
