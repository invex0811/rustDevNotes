//! Shared projects: the link to a project spreadsheet and the e-mail of the
//! person it is shared with. The script checks both again; these give the
//! person an answer before anything goes to Google.

/// The id of a Google spreadsheet from a link to it, or the id itself.
///
/// `https://docs.google.com/spreadsheets/d/<id>/edit#gid=0` → `<id>`.
pub fn spreadsheet_id_from_link(link: &str) -> Option<String> {
    let link = link.trim();
    let is_id_char = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    // ".../spreadsheets/d/<id>/..." or ".../spreadsheets/u/1/d/<id>/...".
    if let Some(start) = link.find("/spreadsheets/") {
        let after = &link[start + "/spreadsheets".len()..];
        let d = after.find("/d/")?;
        let rest = &after[d + "/d/".len()..];
        let id: String = rest.chars().take_while(|&c| is_id_char(c)).collect();
        return (id.len() >= 10).then_some(id);
    }
    (link.len() >= 20 && link.chars().all(is_id_char)).then(|| link.to_owned())
}

/// The link the owner sends: it opens the spreadsheet for the person and is
/// what they paste into "Подключить общий проект".
pub fn spreadsheet_link(spreadsheet_id: &str) -> String {
    format!("https://docs.google.com/spreadsheets/d/{spreadsheet_id}/edit")
}

/// Something like `name@host.domain`, without spaces. Google says the rest.
pub fn looks_like_email(text: &str) -> bool {
    let text = text.trim();
    let Some((name, host)) = text.split_once('@') else {
        return false;
    };
    !name.is_empty()
        && !text.chars().any(char::is_whitespace)
        && !host.contains('@')
        && host
            .split_once('.')
            .is_some_and(|(left, right)| !left.is_empty() && !right.is_empty())
        && !host.ends_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "1AbC-dEf_GhIjKlMnOpQrStUvWxYz0123456789abcd";

    #[test]
    fn finds_the_id_in_any_link_to_the_spreadsheet() {
        for link in [
            format!("https://docs.google.com/spreadsheets/d/{ID}/edit"),
            format!("https://docs.google.com/spreadsheets/d/{ID}/edit#gid=0"),
            format!("  https://docs.google.com/spreadsheets/d/{ID}  "),
            format!("https://docs.google.com/spreadsheets/u/1/d/{ID}/edit?usp=sharing"),
            ID.to_owned(),
        ] {
            assert_eq!(
                spreadsheet_id_from_link(&link).as_deref(),
                Some(ID),
                "{link}"
            );
        }
        assert_eq!(
            spreadsheet_id_from_link(&spreadsheet_link(ID)).as_deref(),
            Some(ID)
        );
    }

    #[test]
    fn other_text_is_not_a_spreadsheet() {
        for text in [
            "",
            "привет",
            "https://docs.google.com/document/d/abc/edit",
            "https://docs.google.com/spreadsheets/d/",
            "https://script.google.com/macros/s/AKfycbx/exec",
            "short-id",
        ] {
            assert_eq!(spreadsheet_id_from_link(text), None, "{text}");
        }
    }

    #[test]
    fn emails_are_checked_loosely() {
        assert!(looks_like_email("friend@example.com"));
        assert!(looks_like_email("  a.b+dev@mail.co.uk "));
        for text in [
            "",
            "friend",
            "@example.com",
            "friend@",
            "friend@host",
            "a b@x.com",
            "a@b@c.com",
            "a@x.",
        ] {
            assert!(!looks_like_email(text), "{text}");
        }
    }
}
