use crate::{INTENDO_URL_SCHEME, SKILL_SHARE_LINK_HOST};

pub fn accepts_scheme(scheme: &str) -> bool {
    matches!(scheme, INTENDO_URL_SCHEME | "zed") // INTENDO: Read old links without claiming their scheme.
}

pub fn path(link: &str) -> Option<&str> {
    let (scheme, path) = link.split_once("://")?;
    accepts_scheme(scheme).then_some(path)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SharedLink {
    File(String),
    Setting(Option<String>),
    Skill,
}

impl SharedLink {
    pub fn parse(link: &str) -> Option<Self> {
        let path = path(link)?;
        if let Some(file) = path.strip_prefix("file")
            && (file.starts_with('/') || file.starts_with("%2F") || file.starts_with("%2f"))
        {
            return Some(Self::File(file.to_owned()));
        }
        match path {
            "settings" | "settings/" => Some(Self::Setting(None)),
            _ if path.split(['?', '/', '#']).next() == Some(SKILL_SHARE_LINK_HOST) => {
                Some(Self::Skill)
            }
            _ => path
                .strip_prefix("settings/")
                .map(|name| Self::Setting(Some(name.to_owned()))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_links_use_our_scheme_and_accept_both() {
        assert_eq!(
            crate::intendo_setting_link("theme"),
            "intendo://settings/theme"
        );
        for prefix in ["intendo://", "zed://"] {
            for suffix in ["settings", "settings/"] {
                assert_eq!(
                    SharedLink::parse(&format!("{prefix}{suffix}")),
                    Some(SharedLink::Setting(None))
                );
            }
            assert_eq!(
                SharedLink::parse(&format!("{prefix}settings/theme")),
                Some(SharedLink::Setting(Some("theme".into())))
            );
        }
    }

    #[test]
    fn unrelated_links_stay_external() {
        for link in [
            "https://settings/theme",
            "https://skill?data=YWJj",
            "intendo://skills",
            "intendo://files/example.rs",
            "zed://skill.example.org",
            "zed://settings-other",
        ] {
            assert_eq!(SharedLink::parse(link), None);
        }
    }
}
