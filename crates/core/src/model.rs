//! Notes, labels and projects with the same fields and values as the
//! Google Sheets format of the web version (`schema_version` 1).

use crate::timestamp::Timestamp;

/// Defines a closed set of values written to the sheet as fixed strings.
macro_rules! sheet_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            /// The value as written to the sheet and the database.
            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $text),+
                }
            }

            /// Reads a sheet value; unknown values give `None`.
            pub fn parse(text: &str) -> Option<Self> {
                match text.trim() {
                    $($text => Some($name::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

sheet_enum! {
    /// Exactly one per note.
    Status { New => "new", Wip => "wip", Done => "done" }
}

impl Status {
    /// A click on the status badge: new → wip → done → new.
    pub fn next(self) -> Self {
        match self {
            Status::New => Status::Wip,
            Status::Wip => Status::Done,
            Status::Done => Status::New,
        }
    }
}

sheet_enum! {
    /// Card background color.
    NoteColor {
        Default => "default",
        Red => "red",
        Violet => "violet",
        Green => "green",
        Yellow => "yellow",
    }
}

sheet_enum! {
    /// The eight colors a label can have.
    LabelColor {
        Violet => "violet",
        Red => "red",
        Blue => "blue",
        Amber => "amber",
        Green => "green",
        Gray => "gray",
        Pink => "pink",
        Teal => "teal",
    }
}

sheet_enum! {
    /// Who created the note.
    Source {
        User => "user",
        AiPaste => "ai_paste",
        AiMcp => "ai_mcp",
    }
}

sheet_enum! {
    /// Access to a project spreadsheet.
    Role { Owner => "owner", Member => "member" }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// UUID of the note.
    pub id: String,
    /// `None` means "Без проекта".
    pub project_id: Option<String>,
    pub title: String,
    pub body: String,
    pub status: Status,
    /// Label names; matched by name without regard to case.
    pub labels: Vec<String>,
    pub color: NoteColor,
    pub pinned: bool,
    pub archived: bool,
    /// Soft delete: the row stays, marked as deleted.
    pub deleted: bool,
    /// Text of the "Как починил" field.
    pub solution: String,
    pub source: Source,
    /// An AI card waiting in "На проверку".
    pub review_pending: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A user's own label as stored in the `labels` sheet. Built-in labels are
/// never stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomLabel {
    pub name: String,
    pub color: LabelColor,
    pub created_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub name: String,
    /// Empty for a project that lives only in the local database.
    pub spreadsheet_id: String,
    pub role: Role,
    pub order: i64,
    pub added_at: Timestamp,
    /// "Убрать из списка": hidden in the app, the spreadsheet stays.
    pub removed: bool,
    /// The owner gave someone access ("Поделиться"). Kept by the script in
    /// the `shared` column; the app never sends it.
    pub shared: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_cycles_through_all_three() {
        assert_eq!(Status::New.next(), Status::Wip);
        assert_eq!(Status::Wip.next(), Status::Done);
        assert_eq!(Status::Done.next(), Status::New);
    }

    #[test]
    fn sheet_values_round_trip() {
        for status in Status::ALL {
            assert_eq!(Status::parse(status.as_str()), Some(*status));
        }
        for color in NoteColor::ALL {
            assert_eq!(NoteColor::parse(color.as_str()), Some(*color));
        }
        for color in LabelColor::ALL {
            assert_eq!(LabelColor::parse(color.as_str()), Some(*color));
        }
        for source in Source::ALL {
            assert_eq!(Source::parse(source.as_str()), Some(*source));
        }
        assert_eq!(LabelColor::ALL.len(), 8);
        assert_eq!(Status::parse("closed"), None);
        assert_eq!(Status::parse(" wip "), Some(Status::Wip));
    }
}
