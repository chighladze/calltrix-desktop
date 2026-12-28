// SIP engine implementation.
// Handles registration, call signaling, media negotiation, and related SIP features.

const USER_AGENT: &str = concat!("Calltrix/", env!("CARGO_PKG_VERSION"));

mod answer;
mod auth;
mod call_control;
mod call_report;
mod completed_ack;
mod dialog;
mod dtmf;
mod engine;
mod hold;
mod inbound;
mod incoming_invite;
mod invite_response;
mod logging;
mod media_controls;
mod messaging;
mod outgoing_invite;
mod parsing;
mod recording;
mod registration;
mod routing;
mod sdes;
mod sdp;
mod state;
mod tls_lifecycle;
#[cfg(test)]
mod tls_tests;
mod transaction;
mod transfer;
mod transport;
mod types;
pub(crate) mod validation;
mod video;
mod wire;

pub(crate) use call_control::EndCallRequest;
pub use engine::SipEngine;

pub(crate) use types::CompletedCallHistory;
pub use types::SipEvent;

#[cfg(test)]
mod parsing_tests;
