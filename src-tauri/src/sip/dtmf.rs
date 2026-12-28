use tracing::debug;

use crate::models::{DtmfMethod, DtmfPayload};

use super::parsing::extract_uri_from_contact;
use super::transaction::generate_branch;
use super::SipEngine;
use super::USER_AGENT;

impl SipEngine {
    pub fn send_dtmf(&self, payload: &DtmfPayload) -> Result<(), String> {
        let dtmf_method = self
            .get_current_settings()
            .map(|s| s.dtmf_method)
            .unwrap_or(DtmfMethod::Auto);

        match dtmf_method {
            DtmfMethod::Auto | DtmfMethod::SipInfo => self.send_dtmf_sip_info(payload),
            DtmfMethod::Rfc2833 | DtmfMethod::Inband => {
                Err("Selected DTMF method is not available in the Windows alpha".to_string())
            }
        }
    }

    fn send_dtmf_sip_info(&self, payload: &DtmfPayload) -> Result<(), String> {
        let Some(socket) = &self.socket else {
            return Err("SIP socket not available".to_string());
        };

        let mut calls = self.calls.write();
        let call = calls.get_mut(&payload.call_id).ok_or("Call not found")?;
        if call.pending_refer.is_some() {
            return Err("Call transfer is still pending".to_string());
        }
        let dest = call.remote_addr.ok_or("No remote address")?;

        let ip = self.contact_ip();
        let port = self.local_port();
        let request_uri = call
            .remote_contact
            .as_deref()
            .and_then(extract_uri_from_contact)
            .unwrap_or_else(|| call.remote_uri.clone());
        let routing = super::transfer::dialog_request_routing(&request_uri, &call.route_set)?;
        let request_uri = routing.request_uri;
        let route_headers = routing.route_headers;

        let to_tag = if call.remote_tag.is_empty() {
            String::new()
        } else {
            format!(";tag={}", call.remote_tag)
        };

        for digit in payload.digits.chars() {
            let branch = generate_branch();
            call.local_cseq += 1;
            let cseq = call.local_cseq;
            let body = format!("Signal={digit}\r\nDuration=160\r\n");
            let msg = format!(
                "INFO {request_uri} SIP/2.0\r\n\
                 Via: SIP/2.0/UDP {ip}:{port};branch={branch}{rport}\r\n\
                 Max-Forwards: 70\r\n\
                 {route_headers}\
                 From: <sip:{user}@{domain}>;tag={local_tag}\r\n\
                 To: <{remote_uri}>{to_tag}\r\n\
                 Call-ID: {call_id_h}\r\n\
                 CSeq: {cseq} INFO\r\n\
                 Content-Type: application/dtmf-relay\r\n\
                 User-Agent: {USER_AGENT}\r\n\
                 Content-Length: {body_len}\r\n\r\n{body}",
                user = call.local_user,
                domain = call.local_domain,
                local_tag = call.local_tag,
                remote_uri = call.remote_uri,
                call_id_h = call.call_id_header,
                body_len = body.len(),
                rport = self.via_rport_param(),
            );

            socket
                .try_send_to(msg.as_bytes(), dest)
                .map_err(|error| format!("Failed to send DTMF: {error}"))?;
        }

        debug!("[SIP] DTMF sent via SIP INFO for call {}", payload.call_id);
        Ok(())
    }
}
