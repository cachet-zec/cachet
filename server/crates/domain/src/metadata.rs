//! Asset metadata: the bridge between the asset description (at most 512
//! bytes, Cachet's cap; the chain carries only its hash) and rich
//! off-chain metadata.
//!
//! Model (v1):
//! - A **metadata bundle** is a JSON document (name, long description,
//!   optional embedded image as a data URI, optional external URL). It is
//!   stored content-addressed by the SHA-256 of its canonical bytes.
//! - The **chain description** — the string committed (as a hash) into the
//!   asset id at issuance — is a compact JSON envelope carrying the display
//!   name and the bundle hash: `{"v":1,"name":"…","sha256":"…"}`.
//!
//! Because the chain description is immutable and participates in the asset
//! id derivation, the bundle is cryptographically bound to the asset
//! forever: anyone can re-hash a served bundle and compare. No registry has
//! to be trusted for integrity — only for availability.

use serde::{Deserialize, Serialize};

use crate::DomainError;

/// Maximum display-name length in bytes (fits comfortably in the 512-byte
/// chain description alongside the envelope and hash).
pub const MAX_NAME_BYTES: usize = 120;
/// Maximum long-description length in bytes.
pub const MAX_LONG_DESCRIPTION_BYTES: usize = 4_096;
/// Maximum embedded image size in bytes (as a data URI, base64 included):
/// about 190 KB of image, generous for a registry that renders thumbnails
/// and modest asset-page images, and a bound on what one upload can cost
/// the operator's disk.
pub const MAX_IMAGE_DATA_URI_BYTES: usize = 256_000;
/// Maximum external URL length in bytes: the de facto ceiling browsers and
/// servers agree on. A link is a pointer, not a place to store content.
pub const MAX_EXTERNAL_URL_BYTES: usize = 2_048;

/// Image mime types the registry accepts. SVG is deliberately excluded:
/// it can embed scripts and the console renders these images.
const ALLOWED_IMAGE_PREFIXES: [&str; 4] = [
    "data:image/png;base64,",
    "data:image/jpeg;base64,",
    "data:image/webp;base64,",
    "data:image/gif;base64,",
];

/// A validated metadata bundle, ready for canonical serialization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataBundle {
    /// Format version; always 1 for now.
    pub v: u32,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_data_uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_url: Option<String>,
}

impl MetadataBundle {
    pub fn new(
        name: impl Into<String>,
        description: Option<String>,
        image_data_uri: Option<String>,
        external_url: Option<String>,
    ) -> Result<Self, DomainError> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(DomainError::InvalidMetadata {
                reason: "name must not be empty",
            });
        }
        if name.len() > MAX_NAME_BYTES {
            return Err(DomainError::InvalidMetadata {
                reason: "name exceeds 120 bytes",
            });
        }
        if let Some(description) = &description {
            if description.len() > MAX_LONG_DESCRIPTION_BYTES {
                return Err(DomainError::InvalidMetadata {
                    reason: "description exceeds 4096 bytes",
                });
            }
        }
        if let Some(image) = &image_data_uri {
            if image.len() > MAX_IMAGE_DATA_URI_BYTES {
                return Err(DomainError::InvalidMetadata {
                    reason: "image exceeds 256000 bytes",
                });
            }
            let Some(prefix) = ALLOWED_IMAGE_PREFIXES
                .iter()
                .find(|prefix| image.starts_with(*prefix))
            else {
                return Err(DomainError::InvalidMetadata {
                    reason: "image must be a png/jpeg/webp/gif base64 data URI",
                });
            };
            if !image_signature_matches(prefix, &image[prefix.len()..]) {
                return Err(DomainError::InvalidMetadata {
                    reason: "image bytes do not start with the signature of the declared format",
                });
            }
        }
        if let Some(url) = &external_url {
            if url.len() > MAX_EXTERNAL_URL_BYTES {
                return Err(DomainError::InvalidMetadata {
                    reason: "external_url exceeds 2048 bytes",
                });
            }
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return Err(DomainError::InvalidMetadata {
                    reason: "external_url must be http(s)",
                });
            }
        }
        Ok(Self {
            v: 1,
            name,
            description,
            image_data_uri,
            external_url,
        })
    }

    /// The exact bytes that get stored and hashed. Serde's field order is
    /// declaration order, so this is deterministic for a given bundle.
    pub fn to_canonical_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("bundle serialization cannot fail")
    }

    /// Decode the raw image bytes and mime type from the embedded data URI.
    pub fn image_parts(&self) -> Option<(&'static str, Vec<u8>)> {
        use base64::Engine;
        let uri = self.image_data_uri.as_deref()?;
        let (mime, prefix) = ALLOWED_IMAGE_PREFIXES.iter().find_map(|prefix| {
            uri.starts_with(prefix).then(|| {
                let mime = prefix
                    .trim_start_matches("data:")
                    .trim_end_matches(";base64,");
                (mime, *prefix)
            })
        })?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&uri[prefix.len()..])
            .ok()?;
        Some((mime, bytes))
    }
}

/// Whether the first bytes of the payload carry the file signature of the
/// declared format. Only the head is decoded (no image library, no full
/// decode): the check refuses a file that merely claims to be an image,
/// while the browser stays the only thing that ever interprets pixels.
fn image_signature_matches(prefix: &str, payload: &str) -> bool {
    use base64::Engine;
    // 24 base64 characters decode to 18 bytes: enough for every signature
    // below (WebP is the longest, 12 bytes).
    let head = payload.get(..24).unwrap_or(payload);
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(head) else {
        return false;
    };
    match prefix {
        "data:image/png;base64," => {
            bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
        }
        "data:image/jpeg;base64," => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "data:image/gif;base64," => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "data:image/webp;base64," => {
            bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP"
        }
        _ => false,
    }
}

/// The compact asset description envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainDescription {
    pub v: u32,
    pub name: String,
    /// SHA-256 of the metadata bundle's canonical bytes, hex-encoded.
    pub sha256: String,
}

impl ChainDescription {
    /// Build the description string to commit at issuance.
    pub fn compose(name: &str, bundle_sha256_hex: &str) -> Result<String, DomainError> {
        let envelope = Self {
            v: 1,
            name: name.to_owned(),
            sha256: bundle_sha256_hex.to_owned(),
        };
        let text = serde_json::to_string(&envelope).expect("envelope serialization cannot fail");
        // Guaranteed by MAX_NAME_BYTES, but the chain rule is the law.
        if text.len() > crate::asset::MAX_ASSET_DESCRIPTION_BYTES {
            return Err(DomainError::InvalidMetadata {
                reason: "composed chain description exceeds 512 bytes",
            });
        }
        Ok(text)
    }

    /// Try to read a chain description as a v1 metadata envelope. Plain
    /// free-text descriptions (or foreign formats) return `None`.
    ///
    /// The hash must be written exactly as [`Self::compose`] writes it: 64
    /// lowercase hex characters. A description that merely looks like an
    /// envelope (uppercase hex, or text where the hash goes) is never shown
    /// as sealed, and the hash of one that is reads the same wherever it is
    /// compared as text: in the console, in image paths, in links.
    pub fn parse(description: &str) -> Option<Self> {
        let envelope: Self = serde_json::from_str(description).ok()?;
        let canonical_hash = envelope.sha256.len() == 64
            && envelope
                .sha256
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        (envelope.v == 1 && canonical_hash).then_some(envelope)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_and_parse_round_trip() {
        let text = ChainDescription::compose("Zcon Ticket", &"ab".repeat(32)).unwrap();
        assert!(text.len() <= crate::asset::MAX_ASSET_DESCRIPTION_BYTES);
        let parsed = ChainDescription::parse(&text).unwrap();
        assert_eq!(parsed.name, "Zcon Ticket");
        assert_eq!(parsed.sha256, "ab".repeat(32));
    }

    #[test]
    fn plain_text_descriptions_are_not_envelopes() {
        assert!(ChainDescription::parse("just a plain description").is_none());
    }

    #[test]
    fn only_a_lowercase_hex_hash_makes_a_sealed_envelope() {
        let envelope = |sha256: &str| format!(r#"{{"v":1,"name":"X","sha256":"{sha256}"}}"#);
        assert!(ChainDescription::parse(&envelope(&"ab".repeat(32))).is_some());
        assert!(ChainDescription::parse(&envelope(&"AB".repeat(32))).is_none());
        assert!(ChainDescription::parse(&envelope(&"zz".repeat(32))).is_none());
        assert!(ChainDescription::parse(&envelope(&"ab".repeat(31))).is_none());
        // 64 bytes, not 64 characters: no multi-byte character slips in.
        let sixty_four_bytes = format!("{}é", "a".repeat(62));
        assert_eq!(sixty_four_bytes.len(), 64);
        assert!(ChainDescription::parse(&envelope(&sixty_four_bytes)).is_none());
    }

    #[test]
    fn bundle_refuses_an_external_url_over_the_ceiling() {
        let url = |length: usize| {
            let prefix = "https://example.com/";
            Some(format!("{prefix}{}", "a".repeat(length - prefix.len())))
        };
        assert!(MetadataBundle::new("X", None, None, url(MAX_EXTERNAL_URL_BYTES)).is_ok());
        assert_eq!(
            MetadataBundle::new("X", None, None, url(MAX_EXTERNAL_URL_BYTES + 1)),
            Err(DomainError::InvalidMetadata {
                reason: "external_url exceeds 2048 bytes"
            })
        );
    }

    #[test]
    fn bundle_refuses_an_image_over_the_ceiling() {
        // A real PNG signature first, so only the size decides.
        let png_head = "iVBORw0KGgo";
        let over = format!(
            "data:image/png;base64,{png_head}{}",
            "A".repeat(MAX_IMAGE_DATA_URI_BYTES)
        );
        assert!(MetadataBundle::new("X", None, Some(over), None).is_err());
        let room = MAX_IMAGE_DATA_URI_BYTES - "data:image/png;base64,".len() - png_head.len();
        let under = format!("data:image/png;base64,{png_head}{}", "A".repeat(room));
        assert!(MetadataBundle::new("X", None, Some(under), None).is_ok());
    }

    #[test]
    fn bundle_rejects_svg_images() {
        let result = MetadataBundle::new(
            "X",
            None,
            Some("data:image/svg+xml;base64,AAAA".to_owned()),
            None,
        );
        assert!(result.is_err());
    }

    #[test]
    fn bundle_accepts_png_and_decodes_image() {
        use base64::Engine;
        let png = base64::engine::general_purpose::STANDARD
            .encode([0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        let bundle = MetadataBundle::new(
            "X",
            Some("desc".into()),
            Some(format!("data:image/png;base64,{png}")),
            Some("https://example.com".into()),
        )
        .unwrap();
        let (mime, bytes) = bundle.image_parts().unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(bytes, [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    }

    #[test]
    fn bundle_refuses_bytes_that_are_not_the_declared_format() {
        use base64::Engine;
        let html = base64::engine::general_purpose::STANDARD.encode(b"<html><script>1</script>");
        for mime in ["png", "jpeg", "webp", "gif"] {
            let result = MetadataBundle::new(
                "X",
                None,
                Some(format!("data:image/{mime};base64,{html}")),
                None,
            );
            assert!(result.is_err(), "{mime} accepted non-image bytes");
        }
        // Every real signature passes.
        let jpeg = base64::engine::general_purpose::STANDARD.encode([0xFF, 0xD8, 0xFF, 0xE0]);
        let gif = base64::engine::general_purpose::STANDARD.encode(b"GIF89a");
        let webp = base64::engine::general_purpose::STANDARD.encode([
            b'R', b'I', b'F', b'F', 0x10, 0, 0, 0, b'W', b'E', b'B', b'P', b'V', b'P', b'8', b' ',
        ]);
        for (mime, payload) in [("jpeg", jpeg), ("gif", gif), ("webp", webp)] {
            assert!(
                MetadataBundle::new(
                    "X",
                    None,
                    Some(format!("data:image/{mime};base64,{payload}")),
                    None
                )
                .is_ok(),
                "{mime} rejected its own signature"
            );
        }
    }

    #[test]
    fn canonical_bytes_are_stable() {
        let bundle = MetadataBundle::new("Stable", None, None, None).unwrap();
        assert_eq!(bundle.to_canonical_bytes(), bundle.to_canonical_bytes());
    }
}
