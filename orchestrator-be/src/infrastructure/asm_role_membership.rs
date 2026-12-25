use strata_asm_admin_types::Role;

use crate::domain::authority::Authority;
use crate::domain::signer_id::SignerId;
use crate::error::AppError;
use crate::infrastructure::asm_rpc;

pub(crate) async fn is_signer_member_for_authority(
    rpc_url: &str,
    authority: Authority,
    signer_pubkey: &str,
) -> Result<bool, AppError> {
    let role = authority_to_role(authority).map_err(AppError::BadRequest)?;
    let authorities = asm_rpc::fetch_authorities(rpc_url)
        .await
        .map_err(AppError::BadRequest)?;
    let authority = authorities.get(&role).ok_or_else(|| {
        AppError::BadRequest(format!("admin state missing authority for role `{role:?}`"))
    })?;
    let Some(signer) = SignerId::from_pubkey_hex(signer_pubkey) else {
        return Ok(false);
    };

    Ok(authority
        .signers
        .iter()
        .any(|address| SignerId::from_program(address.to_byte_array()) == signer))
}

/// The one answer this crate gives to "which ASM role is this authority".
///
/// Listed exhaustively rather than caught by `_`: a catch-all is how the council once sat in an
/// error arm long after it had been mapped everywhere else. The next authority added upstream
/// should stop the build rather than surface as a runtime refusal.
pub(crate) fn authority_to_role(authority: Authority) -> Result<Role, String> {
    match authority {
        Authority::StrataAdmin => Ok(Role::StrataAdministrator),
        Authority::SequencerManager => Ok(Role::StrataSequencerManager),
        Authority::AlpenAdmin => Ok(Role::AlpenAdministrator),
        Authority::SecurityCouncil => Ok(Role::StrataSecurityCouncil),
        // No ASM role upstream.
        Authority::PayoutAdmin => Err(format!(
            "authority `{authority:?}` is not mapped to ASM role authorization yet"
        )),
    }
}

/// Local development only. Sign-in and uploads use the same signer lists.
#[cfg(any(test, feature = "dev-mocks"))]
pub(super) fn mock_authorities() -> asm_admin_core::state::Authorities {
    use asm_admin_core::state::Authority;
    use bitcoin::secp256k1::PublicKey;
    use strata_asm_admin_threshold_sig::P2wpkhAddress;

    let [first, second] = [
        "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
        "02c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5",
    ]
    .map(|key| P2wpkhAddress::from_pubkey(&key.parse::<PublicKey>().expect("valid mock key")));
    let authority = |signers| Authority {
        signers,
        threshold: 2,
        last_seqno: 0,
    };

    [
        (Role::StrataAdministrator, authority(vec![first, second])),
        (Role::StrataSecurityCouncil, authority(vec![first, second])),
        (Role::AlpenAdministrator, authority(vec![first])),
        (Role::StrataSequencerManager, authority(vec![])),
    ]
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payout_admin_is_the_only_unmapped_authority() {
        for (authority, role) in [
            (Authority::StrataAdmin, Role::StrataAdministrator),
            (Authority::SequencerManager, Role::StrataSequencerManager),
            (Authority::AlpenAdmin, Role::AlpenAdministrator),
            (Authority::SecurityCouncil, Role::StrataSecurityCouncil),
        ] {
            assert_eq!(authority_to_role(authority), Ok(role), "{authority:?}");
        }
        assert!(authority_to_role(Authority::PayoutAdmin).is_err());
    }

    #[tokio::test]
    async fn mock_membership_matches_signers_case_insensitive() {
        let is_member = is_signer_member_for_authority(
            "mock://asm-membership",
            Authority::StrataAdmin,
            "0279BE667EF9DCBBAC55A06295CE870B07029BFCDB2DCE28D959F2815B16F81798",
        )
        .await
        .unwrap();

        assert!(is_member);
    }
}
