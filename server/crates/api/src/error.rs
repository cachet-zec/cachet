//! API error type and its RFC 9457 (`application/problem+json`) rendering.

use axum::Json;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use cachet_chain::ChainError;
use cachet_domain::DomainError;
use serde::Serialize;
use utoipa::ToSchema;

/// RFC 9457 problem document. Every non-2xx response uses this shape.
#[derive(Debug, Serialize, ToSchema)]
pub struct ProblemDetails {
    /// Stable, documentation-friendly error identifier.
    #[schema(example = "https://cachetzec.com/problems/asset-finalized")]
    pub r#type: String,
    /// Short human-readable summary.
    pub title: String,
    /// HTTP status code, duplicated for clients that drop it.
    pub status: u16,
    /// Human-readable explanation specific to this occurrence.
    pub detail: String,
}

/// Unified API error: everything a handler can fail with.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error(transparent)]
    Validation(#[from] DomainError),
    #[error(transparent)]
    Chain(#[from] ChainError),
    #[error("{what} not found")]
    NotFound { what: &'static str },
    #[error("this deployment is read-only; minting, transfers and burns are disabled")]
    ReadOnly,
    #[error(
        "hidden by this registry's operator; the on-chain commitment is unaffected and other \
         registries may serve this content"
    )]
    HiddenByOperator,
    #[error("this feature is not enabled on this instance: {reason}")]
    NotConfigured { reason: &'static str },
    #[error(
        "the registry's pending-upload pool is at capacity; retry in a few minutes \
         (bundles that are never minted get swept)"
    )]
    UploadPoolFull,
    #[error(
        "this client has uploaded as many bytes as one address may in half an hour; wait before \
         uploading more (bundles that are never minted are swept after that long)"
    )]
    UploadBytesSpent,
    #[error("the request body is larger than this endpoint accepts ({limit_bytes} bytes at most)")]
    PayloadTooLarge { limit_bytes: usize },
    #[error(
        "this instance is verifying as many swap proofs as it can at once; retry in a few seconds"
    )]
    ProofChecksBusy,
    #[error(
        "this client already has the maximum number of relays in flight; wait for them to \
         settle before sending another"
    )]
    RelayBusy,
    #[error(
        "this client's relay budget for the minute is spent; a mint takes seconds to prove, so \
         wait a minute before sending another"
    )]
    RelayBudgetSpent,
    #[error(
        "this client has landed as many relays as one address may in five minutes; wait a few \
         minutes before sending another"
    )]
    RelayShareSpent,
    #[error(
        "minting through this instance is paused by its operator; the chain is unaffected and \
         a signed transaction can be submitted elsewhere; retry here later"
    )]
    MintsPaused,
    #[error("admin authentication failed")]
    AdminUnauthorized,
    #[error("the swap board is full; try again later")]
    SwapBoardFull,
    #[error("this offer is not open: taken, closed or expired")]
    SwapUnavailable,
    #[error("this client has posted its offers for the hour; try again later")]
    SwapOfferBudgetSpent,
    #[error("invalid query: {0}")]
    BadQuery(String),
}

impl From<axum::extract::rejection::QueryRejection> for ApiError {
    fn from(rejection: axum::extract::rejection::QueryRejection) -> Self {
        Self::BadQuery(rejection.body_text())
    }
}

impl ApiError {
    fn status(&self) -> StatusCode {
        match self {
            Self::Validation(_) | Self::BadQuery(_) => StatusCode::BAD_REQUEST,
            Self::NotFound { .. } => StatusCode::NOT_FOUND,
            Self::ReadOnly => StatusCode::FORBIDDEN,
            Self::HiddenByOperator => StatusCode::GONE,
            Self::NotConfigured { .. } => StatusCode::SERVICE_UNAVAILABLE,
            Self::UploadPoolFull => StatusCode::TOO_MANY_REQUESTS,
            Self::UploadBytesSpent => StatusCode::TOO_MANY_REQUESTS,
            Self::PayloadTooLarge { .. } => StatusCode::PAYLOAD_TOO_LARGE,
            Self::ProofChecksBusy => StatusCode::SERVICE_UNAVAILABLE,
            Self::SwapBoardFull => StatusCode::TOO_MANY_REQUESTS,
            Self::SwapUnavailable => StatusCode::CONFLICT,
            Self::SwapOfferBudgetSpent => StatusCode::TOO_MANY_REQUESTS,
            Self::RelayBusy => StatusCode::TOO_MANY_REQUESTS,
            Self::RelayBudgetSpent => StatusCode::TOO_MANY_REQUESTS,
            Self::RelayShareSpent => StatusCode::TOO_MANY_REQUESTS,
            Self::MintsPaused => StatusCode::SERVICE_UNAVAILABLE,
            Self::AdminUnauthorized => StatusCode::NOT_FOUND,
            Self::Chain(chain_error) => match chain_error {
                ChainError::Rejected { .. } => StatusCode::UNPROCESSABLE_ENTITY,
                ChainError::UnknownAsset(_) => StatusCode::NOT_FOUND,
                ChainError::UnknownTransaction(_) => StatusCode::NOT_FOUND,
                ChainError::AssetFinalized(_) => StatusCode::CONFLICT,
                ChainError::InsufficientFunds { .. } => StatusCode::UNPROCESSABLE_ENTITY,
                ChainError::InvalidRecipient { .. } => StatusCode::BAD_REQUEST,
                ChainError::Unavailable { .. } => StatusCode::SERVICE_UNAVAILABLE,
            },
        }
    }

    /// Stable identifier slug for the problem `type` URI.
    fn slug(&self) -> &'static str {
        match self {
            Self::Validation(_) | Self::BadQuery(_) => "validation",
            Self::NotFound { .. } => "not-found",
            Self::ReadOnly => "read-only-mode",
            Self::HiddenByOperator => "hidden-by-operator",
            Self::NotConfigured { .. } => "not-configured",
            Self::UploadPoolFull => "upload-pool-full",
            Self::UploadBytesSpent => "upload-budget-spent",
            Self::PayloadTooLarge { .. } => "payload-too-large",
            Self::ProofChecksBusy => "busy",
            Self::SwapBoardFull => "swap-board-full",
            Self::SwapUnavailable => "swap-unavailable",
            Self::SwapOfferBudgetSpent => "swap-offer-budget-spent",
            Self::RelayBusy => "relay-busy",
            Self::RelayBudgetSpent => "relay-budget-spent",
            // The same type as the minute's budget: to a client both mean
            // "this will not clear in seconds", and the detail says how long.
            Self::RelayShareSpent => "relay-budget-spent",
            Self::MintsPaused => "mints-paused",
            // 404 on purpose: with no token configured (or a wrong one),
            // the admin surface is indistinguishable from absent.
            Self::AdminUnauthorized => "not-found",
            Self::Chain(chain_error) => match chain_error {
                ChainError::Rejected { .. } => "rejected-by-node",
                ChainError::UnknownAsset(_) => "unknown-asset",
                ChainError::UnknownTransaction(_) => "unknown-transaction",
                ChainError::AssetFinalized(_) => "asset-finalized",
                ChainError::InsufficientFunds { .. } => "insufficient-funds",
                ChainError::InvalidRecipient { .. } => "invalid-recipient",
                ChainError::Unavailable { .. } => "node-unavailable",
            },
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.status();
        // 5xx details could leak infrastructure internals; log them and keep
        // the response generic. 4xx details are for the caller by design.
        let detail = match &self {
            // A pause is a decision, not a failure: its message is for the
            // caller, and a paused instance must not fill its logs with errors.
            Self::MintsPaused => {
                tracing::info!("write path refused: minting is paused");
                self.to_string()
            }
            // Load, not a failure: the caller needs to know to retry, and
            // a busy instance must not log an error per refused take.
            Self::ProofChecksBusy => {
                tracing::debug!("swap take refused: proof checks are at capacity");
                self.to_string()
            }
            _ if status.is_server_error() => {
                tracing::error!(error = %self, "chain backend failure");
                "upstream node is unavailable; retry later".to_owned()
            }
            _ => self.to_string(),
        };

        let body = ProblemDetails {
            r#type: format!("https://cachetzec.com/problems/{}", self.slug()),
            title: status.canonical_reason().unwrap_or("Error").to_owned(),
            status: status.as_u16(),
            detail,
        };
        // Never cacheable: an error is a statement about now, not about
        // content. A 410 in particular is cacheable by default (RFC 9111),
        // and a cached 410 would keep an unhidden bundle "hidden" in a
        // browser or proxy long after the operator reversed the decision.
        (
            status,
            [
                (header::CONTENT_TYPE, "application/problem+json"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            Json(body),
        )
            .into_response()
    }
}
