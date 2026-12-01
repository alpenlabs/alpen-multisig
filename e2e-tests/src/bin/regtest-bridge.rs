//! Creates regtest games using only the public admin roster and fixture operator keys.
#[path = "../../tests/payout_admin_common/mod.rs"]
mod payout_admin_common;

#[path = "../../tests/payout_admin_asm/mod.rs"]
mod payout_admin_asm;

#[allow(dead_code)]
#[path = "../../tests/payout_admin_tools/mod.rs"]
mod payout_admin_tools;

use anyhow::{bail, ensure, Context, Result};
use bitcoin::{
    bip32::{ChildNumber, DerivationPath, Fingerprint, Xpub},
    consensus::encode::deserialize_hex,
    secp256k1::Secp256k1,
    Address, Amount, Network, NetworkKind, OutPoint, Transaction,
};
use payout_admin_common::*;
use payout_admin_core::{
    block_payouts_tx::{self, ChangeOutput, ConnectorRef, FeeInput},
    deployment::account_path,
    report::{Report, ACK_MIN_CONFIRMATIONS},
    test_support::Fixture,
    Deployment,
};
use payout_admin_tools::{electrum, Node};
use serde_json::json;
use std::{
    env,
    fmt::Write as _,
    fs,
    io::{self, Write as _},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

const NACK_TIMELOCK: bitcoin::relative::Height = bitcoin::relative::Height::from_height(1);

const DIRECTORY: &str = "/tmp/payout-test";
const PSBT_REPORT: &str = "psbt-report.json";
const SETUP_FIRST: &str = "Run ./regtest-bridge setup first.";

fn signer_identity(name: &str) -> Result<(Fingerprint, Xpub)> {
    let executable = env::current_exe()?.with_file_name(name);
    // The signer displays its private key on stderr only.
    let output = Command::new(executable).stderr(Stdio::null()).output()?;
    ensure!(output.status.success(), "{name} failed to load its key");
    let text = std::str::from_utf8(&output.stdout)?;
    let field = |prefix| {
        text.lines()
            .find_map(|line| line.strip_prefix(prefix))
            .context("missing signer identity field")
    };

    Ok((
        field("Fingerprint: ")?.parse()?,
        field("Account xpub: ")?.parse()?,
    ))
}

fn prompt<T>(label: &str, parse: impl Fn(&str) -> Option<T>) -> Result<T> {
    loop {
        eprint!("{label}: ");
        io::stderr().flush()?;
        let mut line = String::new();
        ensure!(
            io::stdin().read_line(&mut line)? != 0,
            "No Ledger identity supplied"
        );

        if let Some(value) = parse(line.trim()) {
            return Ok(value);
        }

        eprintln!("Invalid {label}. Try again.");
    }
}

async fn setup(directory: &Path, fixture: &Fixture) -> Result<()> {
    for name in ["admin2", "admin3"] {
        ensure!(
            Path::new("/tmp/payout-signers")
                .join(format!("{name}.tprv"))
                .is_file(),
            "Run ./admin2 and ./admin3 first."
        );
    }

    let second = signer_identity("admin2")?;
    let third = signer_identity("admin3")?;
    let account = prompt("Ledger account xpub (tpub)", |value| {
        value
            .parse::<Xpub>()
            .ok()
            .filter(|key| key.network == NetworkKind::Test && key.depth == 3)
    })?;
    let fingerprint = prompt("Ledger fingerprint (8 hex digits)", |value| {
        value.parse::<Fingerprint>().ok()
    })?;
    let mut roster = String::from("network = \"regtest\"\nthreshold = 2\n");

    for (index, (fingerprint, account)) in [(fingerprint, account), second, third]
        .into_iter()
        .enumerate()
    {
        let number = index + 1;
        writeln!(roster, "\n[[admins]]\nlabel = \"Admin {number}\"\nfingerprint = \"{fingerprint}\"\nxpub = \"{account}\"")?;
    }

    println!("Preparing the bridge. This may take a few minutes...");
    let deployment = Deployment::load(
        &payout_admin_core::SignerRoster::from_toml(&roster)?,
        &fixture.operator_table(),
    )?;
    call(&Node, "createwallet", json!(["payout-phys"])).await;
    fs::create_dir_all(directory)?;
    fs::write(directory.join("signers.toml"), roster)?;
    mine(&Node, 110).await;
    let address = Address::p2tr(
        &Secp256k1::new(),
        deployment.admin_keys()[0],
        None,
        deployment.network(),
    );
    // Several separate coins allow the report sets to be tested while earlier payouts remain pending.
    for _ in 0..6 {
        call(&Node, "sendtoaddress", json!([address.to_string(), 0.01])).await;
    }
    let n_of_n = n_of_n_keypair(fixture, &deployment);
    let mut mature_acks = Vec::new();

    for (number, count) in [(2, 3), (3, 20)] {
        let report = game_report(fixture, &deployment, &n_of_n, true, count).await;
        mature_acks.push(report.counterproof_ack_txid());
        let mut reports = vec![report];

        if number == 2 {
            reports.push(game_report(fixture, &deployment, &n_of_n, false, 1).await);
        }

        fs::write(
            directory.join(format!("report{number}.json")),
            serde_json::to_vec(&reports)?,
        )?;
    }

    mine(&Node, 4).await;
    // Always last: no more blocks after the young ACK reaches two confirmations.
    let young = game_report(fixture, &deployment, &n_of_n, true, 1).await;
    fs::write(directory.join("report1.json"), serde_json::to_vec(&young)?)?;
    let mut indexed = false;
    for _ in 0..120 {
        if electrum(
            "blockchain.transaction.get",
            json!([young.counterproof_ack_txid().to_string(), true]),
        )
        .is_ok_and(|response| response["confirmations"] == 2)
        {
            indexed = true;
            break;
        }

        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    ensure!(indexed, "electrs did not index the young ACK in time");

    for txid in mature_acks {
        let ack = electrum(
            "blockchain.transaction.get",
            json!([txid.to_string(), true]),
        )
        .map_err(|error| anyhow::anyhow!("electrs did not return the ACK {txid}: {error}"))?;
        ensure!(
            ack["confirmations"]
                .as_u64()
                .is_some_and(|count| 6 <= count),
            "electrs reports fewer than 6 confirmations for the ACK {txid}"
        );
    }

    println!("Setup is done. Continue with the next step in the guide.");

    Ok(())
}

async fn game_report(
    fixture: &Fixture,
    deployment: &Deployment,
    n_of_n: &bitcoin::secp256k1::Keypair,
    broadcast_ack: bool,
    claim_count: usize,
) -> Report {
    let (_, ack) = if broadcast_ack {
        acked_game(&Node, fixture, deployment, n_of_n).await
    } else {
        build_game_with_ack(&WalletFunding(&Node), fixture, deployment, n_of_n).await
    };
    let mut contests = Vec::new();
    for _ in 0..claim_count {
        let game = claim_and_contest(&Node, fixture, deployment, n_of_n).await;
        contests.push(game.contest.compute_txid());
    }

    mine(&Node, 1).await;

    Report::from_value(
        json!({
            "version": 2, "network": "regtest", "contestTxids": contests,
            "counterproofAckTxid": ack.compute_txid(),
        }),
        bitcoin::Network::Regtest,
    )
    .unwrap()
}

async fn fresh_psbt(directory: &Path, fixture: &Fixture) -> Result<bitcoin::Psbt> {
    let deployment = Deployment::load(
        &payout_admin_core::SignerRoster::from_toml(
            &fs::read_to_string(directory.join("signers.toml")).context(SETUP_FIRST)?,
        )?,
        &fixture.operator_table(),
    )?;
    // A failed run must not leave the previous run's false-claim report behind.
    match fs::remove_file(directory.join(PSBT_REPORT)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }

    let signer = &deployment.signers()[2];
    let secp = Secp256k1::new();
    let n_of_n = n_of_n_keypair(fixture, &deployment);
    let (_, ack) = acked_game(&Node, fixture, &deployment, &n_of_n).await;

    // The false-claim report must target a different claim by the same operator.
    let game = claim_and_contest(&Node, fixture, &deployment, &n_of_n).await;

    // Reserve each receiving index once, including concurrent or interrupted invocations.
    let mut index = 1u32;
    loop {
        match fs::File::create_new(directory.join(format!("fee-{index}"))) {
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => index += 1,
            Err(error) => return Err(error.into()),
        }

        ChildNumber::from_normal_idx(index)?;
    }

    let receive = DerivationPath::from(vec![
        ChildNumber::Normal { index: 0 },
        ChildNumber::from_normal_idx(index)?,
    ]);
    let internal_key = signer
        .account_xpub()
        .derive_pub(&secp, &receive)?
        .public_key
        .x_only_public_key()
        .0;
    let address = Address::p2tr(&secp, internal_key, None, Network::Regtest);
    let id = call(&Node, "sendtoaddress", json!([address.to_string(), 0.001])).await;
    let raw = call(&Node, "getrawtransaction", json!([id])).await;
    let transaction: Transaction =
        deserialize_hex(raw.as_str().context("missing funding transaction")?)?;
    let (position, output) = transaction
        .output
        .iter()
        .enumerate()
        .find(|(_, output)| output.script_pubkey == address.script_pubkey())
        .context("missing fee output")?;
    let account = account_path(Network::Regtest);
    let fee = FeeInput::new(
        OutPoint::new(transaction.compute_txid(), position.try_into()?),
        output,
        internal_key,
        signer.fingerprint(),
        account.extend(&receive),
    )?;
    let change_path: DerivationPath = "m/1/0".parse()?;
    let change_key = signer
        .account_xpub()
        .derive_pub(&secp, &change_path)?
        .public_key
        .x_only_public_key()
        .0;
    let change = ChangeOutput::new(
        Amount::from_sat(97_000),
        change_key,
        signer.fingerprint(),
        account.extend(&change_path),
    )?;
    mine(&Node, ACK_MIN_CONFIRMATIONS).await;

    let evidence_and_funding = [
        ack.compute_txid(),
        game.contest.compute_txid(),
        transaction.compute_txid(),
    ];
    for _ in 0..120 {
        if evidence_and_funding.iter().all(|txid| {
            electrum("blockchain.transaction.get", json!([txid, true])).is_ok_and(|response| {
                response["confirmations"]
                    .as_u64()
                    .is_some_and(|count| ACK_MIN_CONFIRMATIONS <= count)
            })
        }) {
            let psbt = block_payouts_tx::build_psbt(
                &deployment,
                &[ConnectorRef::new(game.claim.compute_txid())],
                &[fee],
                &change,
            )?;
            let report = Report::from_value(
                json!({
                    "version": 2, "network": "regtest", "contestTxids": [game.contest.compute_txid()],
                    "counterproofAckTxid": ack.compute_txid(),
                }),
                bitcoin::Network::Regtest,
            )
            .map_err(anyhow::Error::msg)?;
            let temporary = directory.join(format!("{PSBT_REPORT}.{index}"));
            fs::write(&temporary, serde_json::to_vec(&report)?)?;
            fs::rename(temporary, directory.join(PSBT_REPORT))?;

            return Ok(psbt);
        }

        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    bail!(
        "electrs did not index {ACK_MIN_CONFIRMATIONS} confirmations for the ACK, contest and fee transaction in time"
    )
}

#[tokio::main]
async fn main() -> Result<()> {
    env::set_var("PAYOUT_TEST_RPC", "http://127.0.0.1:18500");
    env::set_var("PAYOUT_TEST_ELECTRUM", "127.0.0.1:18501");
    let directory = Path::new(DIRECTORY);
    let arguments: Vec<_> = env::args().skip(1).collect();

    match arguments.as_slice() {
        [command] if command == "asm" => {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 18502)).await?;
            payout_admin_asm::serve(listener, &Fixture::new(0, 2)).await?;
        }
        [command] if command == "setup" => setup(directory, &Fixture::new(0, 2)).await?,
        [command] if command == "psbt" => {
            println!("{}", fresh_psbt(directory, &Fixture::new(0, 2)).await?)
        }
        [command] if command == "psbt-report" => {
            println!(
                "{}",
                fs::read_to_string(directory.join(PSBT_REPORT)).context(
                    "Cannot read the false-claim report. Run ./regtest-bridge psbt first."
                )?
            )
        }
        [command] if command == "mine" => mine(&Node, 4).await,
        [command, number] if command == "report" && matches!(number.as_str(), "1" | "2" | "3") => {
            println!(
                "{}",
                fs::read_to_string(directory.join(format!("report{number}.json")))
                    .context(SETUP_FIRST)?
            )
        }
        _ => {
            bail!("Usage: regtest-bridge asm | setup | report <1|2|3> | psbt | psbt-report | mine")
        }
    }

    Ok(())
}
