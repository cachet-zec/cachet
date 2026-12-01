//! Pure business types for Cachet, an issuance console for Zcash Shielded
//! Assets (ZSA / OrchardZSA).
//!
//! This crate is deliberately free of chain, database, and framework
//! dependencies: everything here is testable without a node and stable across
//! upstream protocol churn. Chain-facing conversions live in `cachet-chain`;
//! HTTP DTOs live in `cachet-api`.

pub mod asset;
pub mod decoded;
pub mod id;
pub mod listing;
pub mod metadata;

pub use asset::{
    AccountBalances, AssetDescription, AssetEvent, AssetEventKind, AssetState, AssetSummary,
    BurnRequest, CollectionSummary, Holding, IssuanceReceipt, IssuanceRequest, Recipient,
    TransferRequest,
};
pub use decoded::{DecodedBurn, DecodedIssuance, DecodedIssueAction, DecodedTransaction};
pub use id::{AssetId, TxId};
pub use listing::{AssetListPage, AssetListQuery, ListingOrder, SupplyState, name_rank};
pub use metadata::{ChainDescription, MetadataBundle};

/// Where a display name came from — clients must render names differently
/// depending on how much the chain vouches for them (anti-phishing: a name
/// is never shown without its provenance).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameSource {
    /// Cachet v1 envelope: the name is sealed (via the bundle hash) into
    /// the asset id itself.
    Envelope,
    /// Free-text asset description: issuer-chosen, no format, display
    /// only as an unverified label.
    FreeText,
}

/// Derive the safest display name for a chain description, with its
/// provenance. Returns `None` only for a missing description.
///
/// Every name shown is attacker-authored, sealed or not (a seal proves who
/// minted, not that the name is honest), so every one is cleaned the same
/// way: see [`shown_char`]. An envelope whose name is nothing once cleaned
/// is shown like any other free text, never as a blank sealed name.
pub fn display_name_for(description: &str) -> (String, NameSource) {
    if let Some(envelope) = ChainDescription::parse(description) {
        let name = clean_label(&envelope.name, usize::MAX);
        if !name.is_empty() {
            return (name, NameSource::Envelope);
        }
    }
    if let Some(name) = foreign_json_name(description) {
        return (name, NameSource::FreeText);
    }
    (clean_label(description, usize::MAX), NameSource::FreeText)
}

/// Longest name taken from a foreign JSON description, in characters.
const MAX_FOREIGN_NAME_CHARS: usize = 120;

/// Whether a character of a name stays in what listings show. Dropped:
/// control characters; the bidirectional marks, embeddings, overrides and
/// isolates, which make a string read in another order than it is stored
/// (`safe\u{202E}lmth.exe`); and the zero-width characters (U+200B-U+200D,
/// U+2060, U+FEFF), which make two names that look identical compare
/// different, or hide text inside a name.
fn shown_char(c: char) -> bool {
    !c.is_control()
        && !matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

/// `text` as listings may show it: the characters [`shown_char`] keeps, at
/// most `max_chars` of them, trimmed.
fn clean_label(text: &str, max_chars: usize) -> String {
    let clean: String = text
        .trim()
        .chars()
        .filter(|c| shown_char(*c))
        .take(max_chars)
        .collect();
    clean.trim().to_owned()
}

/// The `name` of a description that is a JSON object in somebody else's
/// format. Still an issuer-chosen, unverified label (the caller keeps it
/// `FreeText`): showing the whole document as the name helps nobody, and
/// the raw description stays available for the identity check.
fn foreign_json_name(description: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(description).ok()?;
    let name = value.as_object()?.get("name")?.as_str()?;
    let clean = clean_label(name, MAX_FOREIGN_NAME_CHARS);
    (!clean.is_empty()).then_some(clean)
}

#[cfg(test)]
mod name_tests {
    use super::*;

    #[test]
    fn a_foreign_json_description_shows_its_name_as_an_unverified_label() {
        let description =
            r#"{"v":1,"name":"Sample Pass #7","standard":"SAMPLE-1","tokenId":"0007"}"#;
        assert_eq!(
            display_name_for(description),
            ("Sample Pass #7".to_owned(), NameSource::FreeText)
        );
    }

    #[test]
    fn json_without_a_usable_name_stays_raw() {
        for description in [
            r#"{"title":"x"}"#,
            r#"{"name":"   "}"#,
            r#"{"name":42}"#,
            r#"["name"]"#,
        ] {
            assert_eq!(
                display_name_for(description),
                (description.to_owned(), NameSource::FreeText)
            );
        }
    }

    #[test]
    fn foreign_names_are_bounded_and_stripped_of_override_characters() {
        let long = format!(r#"{{"name":"{}"}}"#, "a".repeat(500));
        assert_eq!(
            display_name_for(&long).0.chars().count(),
            MAX_FOREIGN_NAME_CHARS
        );
        let tricky = "{\"name\":\"safe\u{202E}evil\"}";
        assert_eq!(display_name_for(tricky).0, "safeevil");
    }

    #[test]
    fn a_real_envelope_still_wins() {
        let text = ChainDescription::compose("Zcon Ticket", &"ab".repeat(32)).unwrap();
        assert_eq!(
            display_name_for(&text),
            ("Zcon Ticket".to_owned(), NameSource::Envelope)
        );
    }

    #[test]
    fn zero_width_characters_are_dropped_from_foreign_names() {
        for hidden in ['\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}', '\u{FEFF}'] {
            let description = format!("{{\"name\":\"Zc{hidden}ash\"}}");
            assert_eq!(display_name_for(&description).0, "Zcash", "{hidden:?}");
        }
    }

    #[test]
    fn sealed_names_and_free_text_are_cleaned_like_foreign_names() {
        // A sealed name is still the minter's words: sealing proves who
        // minted, not that the name is honest.
        let sealed =
            ChainDescription::compose("Zc\u{200B}ash\u{202E}\u{2066}", &"ab".repeat(32)).unwrap();
        assert_eq!(
            display_name_for(&sealed),
            ("Zcash".to_owned(), NameSource::Envelope)
        );
        assert_eq!(
            display_name_for("Plain\u{FEFF} label\u{0007}\u{202D}"),
            ("Plain label".to_owned(), NameSource::FreeText)
        );
    }

    #[test]
    fn an_envelope_whose_name_cleans_to_nothing_is_not_a_sealed_name() {
        let blank = ChainDescription::compose("\u{200B}\u{202E}", &"ab".repeat(32)).unwrap();
        let (name, source) = display_name_for(&blank);
        assert_eq!(source, NameSource::FreeText, "never a blank sealed name");
        assert!(!name.is_empty());
        assert!(name.chars().all(shown_char));
    }
}

/// Errors produced by domain validation rules.
///
/// These are user-facing by design: every variant message must make sense to
/// an API consumer without knowledge of protocol internals.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DomainError {
    #[error("asset description must not be empty")]
    EmptyAssetDescription,

    #[error("asset description must be at most {max} bytes, got {actual}")]
    AssetDescriptionTooLong { max: usize, actual: usize },

    #[error("issuance amount must be greater than zero")]
    ZeroIssuanceAmount,

    #[error("{operation} amount must be greater than zero")]
    ZeroAmount { operation: &'static str },

    #[error("invalid {kind} identifier: expected {expected} hex characters")]
    InvalidId { kind: &'static str, expected: usize },

    #[error("recipient must be a shielded address or `account:N`")]
    InvalidRecipient,

    #[error("invalid metadata: {reason}")]
    InvalidMetadata { reason: &'static str },

    #[error("batch must contain between 1 and {max} items")]
    InvalidBatchSize { max: usize },

    #[error("batch contains duplicate asset descriptions")]
    DuplicateBatchDescription,
}
