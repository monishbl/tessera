//! The keyboard layouts this computer has (xkb's own list, evdev.lst): their
//! codes and names, for Settings → Keyboard and the host that sets them. One
//! is written "de", or "de:nodeadkeys" with its variant.

use std::sync::OnceLock;

/// (code or code:variant, name)
pub type Layout = (String, String);

/// The layouts and variants of an xkb rules list, each layout first, then its variants
pub fn parse(text: &str) -> Vec<Layout> {
    let mut layouts: Vec<(String, String, Vec<Layout>)> = Vec::new();
    let mut section = "";
    for l in text.lines() {
        if let Some(s) = l.strip_prefix('!') {
            section = s.trim();
            continue;
        }
        let Some((code, name)) = l.trim().split_once(char::is_whitespace) else { continue };
        let name = name.trim();
        match section {
            "layout" => layouts.push((code.into(), name.into(), Vec::new())),
            "variant" => {
                // ("nodeadkeys   de: German (no dead keys)")
                if let Some((of, name)) = name.split_once(':') {
                    if let Some(x) = layouts.iter_mut().find(|x| x.0 == of) {
                        x.2.push((format!("{of}:{code}"), name.trim().into()));
                    }
                }
            }
            _ => {}
        }
    }
    layouts.into_iter().flat_map(|(c, n, v)| std::iter::once((c, n)).chain(v)).collect()
}

/// This computer's (read once)
pub fn all() -> &'static [Layout] {
    static ALL: OnceLock<Vec<Layout>> = OnceLock::new();
    ALL.get_or_init(|| ["evdev.lst", "base.lst"].iter().find_map(|f| std::fs::read_to_string(format!("/usr/share/X11/xkb/rules/{f}")).ok()).map(|t| parse(&t)).unwrap_or_default())
}

/// A layout's name, else its code
pub fn name(list: &[Layout], code: &str) -> String {
    list.iter().find(|l| l.0 == code).map_or_else(|| code.to_string(), |l| l.1.clone())
}

/// Those whose name or code has the words (names that start with them first)
pub fn search<'a>(list: &'a [Layout], query: &str, n: usize) -> Vec<&'a Layout> {
    let q = query.trim().to_lowercase();
    let mut hits: Vec<&Layout> = list.iter().filter(|l| l.1.to_lowercase().contains(&q) || l.0 == q).collect();
    hits.sort_by_key(|l| !(l.0 == q || l.1.to_lowercase().starts_with(&q)));
    hits.truncate(n);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_layouts_and_variants() {
        let l = parse("! model\n  pc105 Generic\n\n! layout\n  de              German\n  us              English (US)\n\n! variant\n  nodeadkeys      de: German (no dead keys)\n  intl            us: English (US, intl., with dead keys)\n\n! option\n  grp  Switching\n");
        assert_eq!(l.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["de", "de:nodeadkeys", "us", "us:intl"]);
        assert_eq!(name(&l, "de:nodeadkeys"), "German (no dead keys)");
        assert_eq!(name(&l, "zz"), "zz");
        assert_eq!(search(&l, "engl", 1)[0].0, "us");
        assert_eq!(search(&l, "de", 9)[0].0, "de");
    }
}
