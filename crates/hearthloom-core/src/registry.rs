//! Which outside services a node uses for embers, host updates and sign-in
//! relays. Each is its own setting (0.5.103), and each falls back to the
//! older single `HEARTHLOOM_REGISTRY_URL`, which used to pick all three:
//! a node can add a public ember gallery without moving where its updates
//! and sign-in relays come from. Nothing is set by default, so a
//! self-hosted node contacts none of them unless its owner chooses.

/// The public ember registry's address, named `public` in any registry
/// setting or `--registry` flag. Naming it is never using it: a node
/// contacts it only when its owner sets a registry setting to `public` (or
/// to this address). What it serves is trusted only through its root key,
/// pinned in `PUBLIC_ROOT_KEYS`.
pub const PUBLIC_REGISTRY: &str = "https://hearthloom.metavert.io";

/// The public registry's root key fingerprints (`ed25519:` + the first 32
/// hex digits of the SHA-256 of the key's 32 bytes), which its `keys.json`
/// must be signed by (daemon `registry_trust.rs`). The root is kept offline;
/// a rotation lists the new root here beside the old one for a release,
/// since `keys.json` carries both signatures through it.
pub const PUBLIC_ROOT_KEYS: &[&str] = &["ed25519:2e2f2e2522c81b5d848202ce78e246e3"];

/// The older setting that picks all three when the newer ones are unset.
pub const LEGACY_SETTING: &str = "HEARTHLOOM_REGISTRY_URL";

/// Where the ember gallery, search and installs come from.
pub const EMBER_REGISTRY_SETTING: &str = "HEARTHLOOM_EMBER_REGISTRY";

/// Where the host's own update check looks.
pub const UPDATE_CHANNEL_SETTING: &str = "HEARTHLOOM_UPDATE_CHANNEL_URL";

/// Where the shared Google sign-in client and the ember sign-in relays live.
pub const RELAY_SETTING: &str = "HEARTHLOOM_RELAY_URL";

/// A registry setting's value as a root URL in one spelling (`normalize`):
/// `public` (any case) names the public registry. None when empty, or for
/// `public` while this build names no public registry.
pub fn registry_root(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        None
    } else if value.trim_end_matches('/').eq_ignore_ascii_case("public") {
        public_registry()
    } else {
        Some(normalize(value))
    }
}

/// A registry address in one spelling, so two spellings of one registry
/// compare equal: scheme and host lowercased, the default port (443 for
/// https, 80 for http) dropped, no trailing slash.
pub fn normalize(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let scheme = scheme.to_ascii_lowercase();
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let mut authority = authority.to_ascii_lowercase();
    for (s, port) in [("https", ":443"), ("http", ":80")] {
        if scheme == s && authority.ends_with(port) {
            authority.truncate(authority.len() - port.len());
        }
    }
    format!("{scheme}://{authority}{path}")
}

/// Do two registry addresses name the same registry?
pub fn same_registry(a: &str, b: &str) -> bool {
    normalize(a) == normalize(b)
}

/// The public registry's address, if this build names one.
pub fn public_registry() -> Option<String> {
    Some(PUBLIC_REGISTRY.trim())
        .filter(|u| !u.is_empty())
        .map(normalize)
}

/// Is this the public registry?
pub fn is_public(root: &str) -> bool {
    public_registry().is_some_and(|p| same_registry(&p, root))
}

/// The first of `settings` that is set to something, as a root URL. A
/// setting that says `public` while this build names no public registry
/// stops there (None): it never falls through to another one.
pub fn from_settings(settings: &[&str], read: impl Fn(&str) -> Option<String>) -> Option<String> {
    let value = settings
        .iter()
        .find_map(|name| read(name).filter(|v| !v.trim().is_empty()))?;
    registry_root(&value)
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The ember registry: `HEARTHLOOM_EMBER_REGISTRY`, else the older setting.
pub fn ember_registry() -> Option<String> {
    from_settings(&[EMBER_REGISTRY_SETTING, LEGACY_SETTING], env)
}

/// The host update channel: `HEARTHLOOM_UPDATE_CHANNEL_URL`, else the older
/// setting.
pub fn update_channel() -> Option<String> {
    from_settings(&[UPDATE_CHANNEL_SETTING, LEGACY_SETTING], env)
}

/// The sign-in relay: `HEARTHLOOM_RELAY_URL`, else the older setting.
pub fn relay() -> Option<String> {
    from_settings(&[RELAY_SETTING, LEGACY_SETTING], env)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn reader(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn test_each_service_has_its_own_setting_and_falls_back_to_the_old_one() {
        let only_old = reader(&[(LEGACY_SETTING, "https://hosted.example/")]);
        for settings in [
            [EMBER_REGISTRY_SETTING, LEGACY_SETTING],
            [UPDATE_CHANNEL_SETTING, LEGACY_SETTING],
            [RELAY_SETTING, LEGACY_SETTING],
        ] {
            assert_eq!(
                from_settings(&settings, &only_old).as_deref(),
                Some("https://hosted.example")
            );
        }
        // the public gallery added: updates and relays stay where they were
        let both = reader(&[
            (LEGACY_SETTING, "https://hosted.example"),
            (EMBER_REGISTRY_SETTING, "public"),
        ]);
        // `public` with no public address names nothing — never the next one
        assert_eq!(
            from_settings(&[EMBER_REGISTRY_SETTING, LEGACY_SETTING], &both),
            public_registry()
        );
        assert_eq!(
            from_settings(&[UPDATE_CHANNEL_SETTING, LEGACY_SETTING], &both).as_deref(),
            Some("https://hosted.example")
        );
        assert_eq!(
            from_settings(&[RELAY_SETTING, LEGACY_SETTING], &both).as_deref(),
            Some("https://hosted.example")
        );
        // an empty newer setting doesn't hide the older one; nothing set = none
        let blank = reader(&[
            (EMBER_REGISTRY_SETTING, "  "),
            (LEGACY_SETTING, "x.example"),
        ]);
        assert_eq!(
            from_settings(&[EMBER_REGISTRY_SETTING, LEGACY_SETTING], &blank).as_deref(),
            Some("x.example")
        );
        assert_eq!(
            from_settings(&[RELAY_SETTING, LEGACY_SETTING], reader(&[])),
            None
        );
    }

    #[test]
    fn test_public_names_the_public_registry() {
        assert_eq!(registry_root("public"), public_registry());
        assert_eq!(registry_root(" PUBLIC/ "), public_registry());
        assert_eq!(
            registry_root("publicity.example").as_deref(),
            Some("publicity.example")
        );
        assert_eq!(registry_root(""), None);
    }

    #[test]
    fn test_one_registry_has_one_spelling() {
        assert_eq!(normalize("HTTPS://R.Example:443/"), "https://r.example");
        assert_eq!(
            normalize("http://r.example:80/registry/"),
            "http://r.example/registry"
        );
        assert_eq!(
            normalize("https://r.example:8443"),
            "https://r.example:8443"
        );
        // the path keeps its case: it's the registry's to name
        assert_eq!(
            normalize("https://R.example/Base"),
            "https://r.example/Base"
        );
        assert!(same_registry("https://r.example", "HTTPS://r.EXAMPLE:443/"));
        assert!(!same_registry("https://r.example", "http://r.example"));
    }
}
