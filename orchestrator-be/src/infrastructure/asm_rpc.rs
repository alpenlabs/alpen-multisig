//! One read of the ASM's `strata_asm_getStatus`, decoded into the subprotocol states the
//! orchestrator asks about. Every live ASM read in this crate goes through here.

use asm_admin_core::state::{authorities, decode_admin, decode_anchor, Authorities};
use serde_json::{json, Value};
use strata_asm_common::{AnchorState, SectionStateExt, Subprotocol};
use strata_asm_proto_bridge::{BridgeStateV1, BridgeSubprotoV1};

use crate::infrastructure::{http_client, rpc_timeout};

/// The current `AnchorState`, as the ASM reports it.
pub(crate) async fn fetch_anchor_state(rpc_url: &str) -> Result<AnchorState, String> {
    let status_result = rpc_call(rpc_url, "strata_asm_getStatus", json!([])).await?;
    decode_anchor(&status_result).map_err(|error| error.to_string())
}

pub(crate) async fn fetch_authorities(rpc_url: &str) -> Result<Authorities, String> {
    #[cfg(any(test, feature = "dev-mocks"))]
    if rpc_url == "mock://asm-membership" {
        return Ok(super::asm_role_membership::mock_authorities());
    }

    let anchor = fetch_anchor_state(rpc_url).await?;
    let admin = decode_admin(&anchor).map_err(|error| error.to_string())?;

    Ok(authorities(&admin))
}

pub(crate) async fn rpc_call(rpc_url: &str, method: &str, params: Value) -> Result<Value, String> {
    let client = http_client::shared();
    let payload = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params
    });

    let response = rpc_timeout::with_rpc_timeout(
        &format!("ASM RPC `{method}`"),
        client.post(rpc_url).json(&payload).send(),
    )
    .await?;

    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "RPC method `{method}` returned unexpected status code: {status}"
        ));
    }

    let body: Value =
        rpc_timeout::with_rpc_timeout(&format!("ASM RPC `{method}` body"), response.json()).await?;

    if let Some(err) = body.get("error") {
        let base = format!("RPC method `{method}` returned JSON-RPC error: {err}");
        if method == "strata_asm_getStatus" && err.to_string().contains("\"code\":-32601") {
            return Err(format!(
				"{base}. This usually means `STRATA_ADMIN_STATE_RPC_URL` points to a non-ASM endpoint."
			));
        }
        return Err(base);
    }

    body.get("result")
        .cloned()
        .ok_or_else(|| format!("RPC method `{method}` response does not contain `result`: {body}"))
}

pub(crate) fn decode_bridge_state(anchor: &AnchorState) -> Result<BridgeStateV1, String> {
    let id = BridgeSubprotoV1::ID;
    let section = anchor.find_section(id).ok_or_else(|| {
        format!("AnchorState has no bridge-v1 subprotocol section (expected id {id})")
    })?;
    section
        .try_to_state::<BridgeSubprotoV1>()
        .map_err(|e| format!("BridgeV1 section SSZ decode failed: {e:?}"))
}
