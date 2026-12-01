//! Which outside services a node uses for embers, host updates and sign-in
//! relays. Each is its own setting (0.5.103), and each falls back to the
//! older single `HEARTHLOOM_REGISTRY_URL`, which used to pick all three:
//! a node can add a public ember gallery without moving where its updates
//! and sign-in relays come from. Nothing is set by default, so a
//! self-hosted node contacts none of them unless its owner chooses.

/// The public ember registry's address, named `public` in any registry
/// setting or `--registry` flag. Empty until the address is settled: until
/// then `public` names nothing.
pub const PUBLIC_REGISTRY: &str = "";

/// The public registry's root key fingerprints (`ed25519:` + 32 hex), which
/// its `keys.json` must be signed by (daemon `registry_trust.rs`). Empty
/// until its keys are made: until then the public registry's approvals
/// count for nothing on any node.
pub const PUBLIC_ROOT_KEYS: &[&str] = &[];

/// The older setting that picks all three when the newer ones are unset.
pub const LEGACY_SETTING: &str = "HEARTHLOOM_REGISTRY_URL";

/// Where the ember gallery, search and installs come from.
pub const EMBER_REGISTRY_SETTING: &str = "HEARTHLOOM_EMBER_REGISTRY";

/// Where the host's own update check looks.
pub const UPDATE_CHANNEL_SETTING: &str = "HEARTHLOOM_UPDATE_CHANNEL_URL";

/// Where the shared Google sign-in client and the ember sign-in relays live.
pub const RELAY_SETTING: &str = "HEARTHLOOM_RELAY_URL";

/// A registry setting's value as a root URL, without a trailing slash:
/// `public` (any case) names the public registry. None when empty.
pub fn registry_root(value: &str) -> Option<String> {
    let value = value.trim().trim_end_matches('/');
    if value.is_empty() {
        None
    } else if value.eq_ignore_ascii_case("public") {
        public_registry()
    } else {
        Some(value.to_string())
    }
}

/// The public registry's address, if this build names one.
pub fn public_registry() -> Option<String> {
    Some(PUBLIC_REGISTRY.trim_end_matches('/'))
        .filter(|u| !u.is_empty())
        .map(String::from)
}

/// The first of `settings` that is set to something, as a root URL.
pub fn from_settings(settings: &[&str], read: impl Fn(&str) -> Option<String>) -> Option<String> {
    settings
        .iter()
        .find_map(|name| read(name).and_then(|v| registry_root(&v)))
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
        assert_eq!(
            from_settings(&[EMBER_REGISTRY_SETTING, LEGACY_SETTING], &both),
            public_registry().or_else(|| Some("https://hosted.example".into()))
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
}
