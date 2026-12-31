use desktop_app::{
    application::asm_admin::{
        AsmAdminState, ImportResult, Overview, OwnSend, PreparedCancel, RaisePreview, SendPreview,
        SignatureFile, Sync,
    },
    domain::authority::Authority,
};
use tauri::State;

pub(super) fn sequence_number(text: &str) -> Result<u64, String> {
    text.parse().map_err(|_| "Invalid sequence number".into())
}

#[tauri::command]
pub async fn asm_admin_overview(
    app: State<'_, AsmAdminState>,
    authority: Authority,
) -> Result<Overview, String> {
    app.overview(authority).await
}

#[tauri::command]
pub async fn asm_admin_sync(
    app: State<'_, AsmAdminState>,
    authority: Authority,
    base_url: String,
) -> Result<Sync, String> {
    Ok(app.synchronize(authority, &base_url).await)
}

#[tauri::command]
pub async fn asm_admin_look_up_outcomes(
    app: State<'_, AsmAdminState>,
    authority: Authority,
) -> Result<bool, String> {
    app.look_up_outcomes(authority)
        .await
        .inspect_err(|error| tracing::debug!(%error, "outcome lookup failed"))
}

#[tauri::command]
pub async fn asm_admin_next_seq_no(
    app: State<'_, AsmAdminState>,
    authority: Authority,
) -> Result<String, String> {
    Ok(app.next_seq_no(authority).await?.to_string())
}

#[tauri::command]
pub async fn asm_admin_create(
    app: State<'_, AsmAdminState>,
    authority: Authority,
    seq_no: String,
    action_hex: String,
    signer_pubkey: String,
    signature_hex: String,
) -> Result<String, String> {
    app.create(
        authority,
        sequence_number(&seq_no)?,
        action_hex,
        SignatureFile {
            signer_pubkey,
            signature_hex,
        },
    )
    .await
}

#[tauri::command]
pub async fn asm_admin_sign(
    app: State<'_, AsmAdminState>,
    authority: Authority,
    bundle_id: String,
    signer_pubkey: String,
    signature_hex: String,
) -> Result<String, String> {
    app.sign(
        authority,
        &bundle_id,
        SignatureFile {
            signer_pubkey,
            signature_hex,
        },
    )
    .await
}

#[tauri::command]
pub async fn asm_admin_import_bundle(
    app: State<'_, AsmAdminState>,
    authority: Authority,
    text: String,
) -> Result<ImportResult, String> {
    app.import_bundle(authority, &text).await
}

#[tauri::command]
pub async fn asm_admin_export_bundle(
    app: State<'_, AsmAdminState>,
    authority: Authority,
    bundle_id: String,
) -> Result<String, String> {
    app.export_bundle(authority, &bundle_id).await
}

#[tauri::command]
pub async fn asm_admin_prepare_cancel(
    app: State<'_, AsmAdminState>,
    authority: Authority,
    bundle_id: String,
) -> Result<PreparedCancel, String> {
    app.prepare_cancel(authority, &bundle_id).await
}

#[tauri::command]
pub async fn asm_admin_cancel(
    app: State<'_, AsmAdminState>,
    authority: Authority,
    target_bundle_id: String,
    seq_no: String,
    action_hex: String,
    signer_pubkey: String,
    signature_hex: String,
) -> Result<String, String> {
    app.cancel(
        authority,
        &target_bundle_id,
        sequence_number(&seq_no)?,
        action_hex,
        SignatureFile {
            signer_pubkey,
            signature_hex,
        },
    )
    .await
}

#[tauri::command]
pub async fn asm_admin_prepare_send(
    app: State<'_, AsmAdminState>,
    authority: Authority,
    bundle_id: String,
    fee_rate_sat_per_kvb: u64,
) -> Result<SendPreview, String> {
    app.prepare_send(authority, &bundle_id, fee_rate_sat_per_kvb)
        .await
}

#[tauri::command]
pub async fn asm_admin_send(
    app: State<'_, AsmAdminState>,
    authority: Authority,
    preview: SendPreview,
    base_url: Option<String>,
) -> Result<OwnSend, String> {
    app.send_with_coordinator(authority, preview, base_url.as_deref())
        .await
}

#[tauri::command]
pub async fn asm_admin_prepare_raise_fee(
    app: State<'_, AsmAdminState>,
    authority: Authority,
    bundle_id: String,
    reveal_txid: String,
    fee_rate_sat_per_kvb: u64,
) -> Result<RaisePreview, String> {
    app.prepare_raise_fee(authority, &bundle_id, &reveal_txid, fee_rate_sat_per_kvb)
        .await
}

#[tauri::command]
pub async fn asm_admin_raise_fee(
    app: State<'_, AsmAdminState>,
    authority: Authority,
    preview: RaisePreview,
) -> Result<OwnSend, String> {
    app.raise_fee(authority, preview).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signing_ipc_keeps_the_full_sequence_number() {
        let number = u64::MAX.to_string();
        let digest =
            crate::commands::signing::compute_sighash(number.clone(), "010a".into()).unwrap();
        assert_eq!(serde_json::to_value(digest).unwrap()["seqno"], number);
        let message =
            crate::commands::signing::render_signing_message(number.clone(), "010a".into())
                .unwrap();
        assert!(message.contains(&number));
        assert!(sequence_number("18446744073709551616").is_err());
    }
}
