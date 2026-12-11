//! Electrum lookups for block payouts bundles.

use std::collections::{hash_map::Entry, BTreeMap, BTreeSet, HashMap};

use bdk_electrum::electrum_client::{
    Client, ElectrumApi, Error, GetHistoryRes, ListUnspentRes, Param,
};
use bitcoin::{OutPoint, Script, ScriptBuf, Transaction, TxOut, Txid};
use serde_json::Value;

use crate::past::{ChainCheck, ChainFacts};
use crate::wire::unix_seconds;

/// How a caller asks for a parent transaction. A raw request (coordinator) counts every protocol
/// error as a missing parent. A verbose request (app) tells an unavailable server from a missing
/// parent.
#[derive(Clone, Copy)]
pub enum ParentRequest {
    Raw,
    Verbose,
}

/// The transaction with ID `txid`, `None` if the server does not know it.
fn transaction(
    client: &Client,
    txid: Txid,
    request: ParentRequest,
) -> Result<Option<Transaction>, Error> {
    if let ParentRequest::Verbose = request {
        return verbose_transaction(client, txid)?
            .map(|value| decode_transaction(&value, txid))
            .transpose();
    }

    match client.transaction_get(&txid) {
        Ok(transaction) if transaction.compute_txid() == txid => Ok(Some(transaction)),
        Ok(_) => Err(Error::Message("transaction mismatch".into())),
        // Electrum answers an unknown transaction with a protocol error.
        Err(Error::Protocol(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Fetches each parent once. Unknown parents and missing output indices are absent from the map.
pub fn spent_outputs(
    client: &Client,
    outpoints: &BTreeSet<OutPoint>,
    request: ParentRequest,
) -> Result<HashMap<OutPoint, TxOut>, Error> {
    let mut transactions = HashMap::new();
    let mut outputs = HashMap::new();
    for &outpoint in outpoints {
        let parent = cached(&mut transactions, outpoint.txid, || {
            transaction(client, outpoint.txid, request)
        })?;
        let Some(parent) = parent else {
            continue;
        };
        let output = usize::try_from(outpoint.vout)
            .ok()
            .and_then(|vout| parent.output.get(vout));

        if let Some(output) = output {
            outputs.insert(outpoint, output.clone());
        }
    }

    Ok(outputs)
}

/// Whether `error` is Electrum's explicit answer that it knows no such transaction: bitcoind's
/// code -5 or one of its texts. electrs relays bitcoind's text with its own code; a bitcoind
/// without `-txindex` says "No such mempool transaction". Every other error leaves the lookup
/// unanswered.
fn is_unknown_transaction(error: &Error, no_txindex_answer_is_unknown: bool) -> bool {
    let Error::Protocol(response) = error else {
        return false;
    };

    response["code"] == -5
        || response["message"]
            .as_str()
            .or(response.as_str())
            .is_some_and(|message| {
                let message = message.to_ascii_lowercase();

                message.contains("no such mempool or blockchain transaction")
                    || (no_txindex_answer_is_unknown
                        && message.contains("no such mempool transaction"))
                    || message.contains("transaction not found")
                    || message.contains("missing transaction")
            })
}

/// Electrum's verbose answer for `txid`, or `None` when it says that it knows no such transaction.
fn verbose_transaction(client: &Client, txid: Txid) -> Result<Option<Value>, Error> {
    fetch_verbose(client, txid, true)
}

/// The verbose answer for a false-claim report check. Here "No such mempool transaction" is an
/// error and not an unknown transaction.
pub fn report_transaction(client: &Client, txid: Txid) -> Result<Option<Value>, Error> {
    fetch_verbose(client, txid, false)
}

fn fetch_verbose(
    client: &Client,
    txid: Txid,
    no_txindex_answer_is_unknown: bool,
) -> Result<Option<Value>, Error> {
    match client.raw_call(
        "blockchain.transaction.get",
        [Param::String(txid.to_string()), Param::Bool(true)],
    ) {
        Ok(value) => Ok(Some(value)),
        Err(error) if is_unknown_transaction(&error, no_txindex_answer_is_unknown) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Decodes the transaction body of a verbose response and verifies the requested ID.
pub fn decode_transaction(value: &Value, txid: Txid) -> Result<Transaction, Error> {
    let encoded = value["hex"]
        .as_str()
        .ok_or_else(|| Error::Message("Electrum verbose transaction has no hex".into()))?;
    let bytes = hex::decode(encoded).map_err(|error| Error::Message(error.to_string()))?;
    let transaction: Transaction = bitcoin::consensus::deserialize(&bytes)?;

    if transaction.compute_txid() != txid {
        return Err(Error::Message(
            "Electrum returned a different transaction".into(),
        ));
    }

    Ok(transaction)
}

/// Excludes the transaction itself. A report checks the outpoint before a spending transaction exists.
fn is_conflict(own: Option<Txid>, outpoint: OutPoint, spender: &Transaction) -> bool {
    own.is_none_or(|own| spender.compute_txid() != own)
        && spender
            .input
            .iter()
            .any(|input| input.previous_output == outpoint)
}

/// A full history scan also reports a lookup failure after a confirmed spend was found.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HistoryScan {
    Full,
    FirstConflict,
}

/// Caches script and transaction lookups for one pass over a set of inputs.
#[derive(Default)]
pub struct SpendCheck {
    unspent: HashMap<ScriptBuf, Vec<ListUnspentRes>>,
    histories: HashMap<ScriptBuf, Vec<GetHistoryRes>>,
    spenders: HashMap<Txid, Transaction>,
}

fn cached<Key: Eq + std::hash::Hash, Value>(
    entries: &mut HashMap<Key, Value>,
    key: Key,
    fetch: impl FnOnce() -> Result<Value, Error>,
) -> Result<&Value, Error> {
    match entries.entry(key) {
        Entry::Occupied(entry) => Ok(entry.into_mut()),
        Entry::Vacant(slot) => Ok(slot.insert(fetch()?)),
    }
}

impl SpendCheck {
    /// Whether a confirmed transaction spends this output of a false-claim report.
    pub fn is_spent_in_block(
        &mut self,
        client: &Client,
        outpoint: OutPoint,
        script: &Script,
    ) -> Result<bool, Error> {
        Ok(self
            .mined_spend_height(client, None, outpoint, script, HistoryScan::Full)?
            .is_some())
    }

    fn mined_spend_height(
        &mut self,
        client: &Client,
        own: Option<Txid>,
        outpoint: OutPoint,
        script: &Script,
        scan: HistoryScan,
    ) -> Result<Option<u64>, Error> {
        let unspent = cached(&mut self.unspent, script.to_owned(), || {
            client.script_list_unspent(script)
        })?;

        if unspent.iter().any(|coin| {
            coin.tx_hash == outpoint.txid && u32::try_from(coin.tx_pos).ok() == Some(outpoint.vout)
        }) {
            return Ok(None);
        }

        // Absence from listunspent can be a mempool spend. Only a mined spender counts.
        let history = cached(&mut self.histories, script.to_owned(), || {
            client.script_get_history(script)
        })?;
        let mut mined = None;
        for record in history {
            let Ok(height) = u64::try_from(record.height) else {
                continue;
            };

            if height == 0 || Some(record.tx_hash) == own {
                continue;
            }

            let spender = cached(&mut self.spenders, record.tx_hash, || {
                client.transaction_get(&record.tx_hash)
            })?;

            if is_conflict(own, outpoint, spender) {
                if scan == HistoryScan::FirstConflict {
                    return Ok(Some(height));
                }

                mined = Some(height);
            }
        }

        Ok(mined)
    }
}

/// Looks up confirmations, block times, and confirmed conflicts for one refresh.
pub fn chain_facts(
    client: &Client,
    checks: &[ChainCheck],
    scan: HistoryScan,
) -> Result<BTreeMap<Txid, ChainFacts>, Error> {
    let tip = u64::try_from(client.block_headers_subscribe()?.height)
        .map_err(|error| Error::Message(error.to_string()))?;
    let mut spends = SpendCheck::default();
    let mut facts = BTreeMap::new();
    for check in checks {
        let mut chain = ChainFacts::default();

        if let Some(value) = verbose_transaction(client, check.txid)? {
            chain.confirmations = value["confirmations"].as_u64().unwrap_or(0);

            if 0 < chain.confirmations {
                chain.block_time = value["blocktime"]
                    .as_u64()
                    .and_then(|seconds| unix_seconds::moment(seconds).ok());
            }
        } else {
            // A transaction that Electrum knows has no confirmed conflict: a block that confirms
            // a conflict removes it. Look for one only otherwise.
            for (outpoint, script) in &check.inputs {
                if let Some(height) =
                    spends.mined_spend_height(client, Some(check.txid), *outpoint, script, scan)?
                {
                    let confirmations = tip.saturating_add(1).saturating_sub(height);
                    chain.conflict_confirmations = chain.conflict_confirmations.max(confirmations);
                }
            }
        }

        facts.insert(check.txid, chain);
    }

    Ok(facts)
}

#[cfg(test)]
mod tests {
    use bitcoin::{absolute::LockTime, hashes::Hash, transaction::Version, TxIn};

    use serde_json::json;

    use super::*;

    #[test]
    fn only_an_explicit_not_found_answer_means_an_unknown_transaction() {
        for response in [
            serde_json::json!({"code": -5, "message": "anything"}),
            serde_json::json!({"code": 2, "message": "No such mempool or blockchain transaction. Use gettransaction for wallet transactions."}),
            // electrs 0.10.7 in front of a bitcoind without -txindex.
            serde_json::json!({"code": 2, "message": "No such mempool transaction. Use -txindex or provide a block hash to enable blockchain transaction queries. Use gettransaction for wallet transactions."}),
            serde_json::json!("missing transaction"),
        ] {
            assert!(is_unknown_transaction(&Error::Protocol(response), true));
        }

        // A busy or failing server is not an answer: the lookup stays open.
        for response in [
            serde_json::json!({"code": -32603, "message": "internal error"}),
            serde_json::json!({"code": -101, "message": "excessive resource usage"}),
            serde_json::json!("server busy"),
        ] {
            assert!(!is_unknown_transaction(&Error::Protocol(response), true));
        }
    }

    #[test]
    fn a_transaction_is_never_its_own_conflict() {
        let outpoint = OutPoint::new(Txid::from_byte_array([1; 32]), 0);
        let spender = |lock_time: u32| Transaction {
            version: Version::TWO,
            lock_time: LockTime::from_consensus(lock_time),
            input: vec![TxIn {
                previous_output: outpoint,
                ..TxIn::default()
            }],
            output: Vec::new(),
        };
        let own = spender(0);
        let other = spender(1);

        assert!(!is_conflict(Some(own.compute_txid()), outpoint, &own));
        assert!(is_conflict(Some(own.compute_txid()), outpoint, &other));
        assert!(!is_conflict(
            Some(own.compute_txid()),
            OutPoint::new(outpoint.txid, 1),
            &other
        ));
    }

    #[test]
    fn electrum_mempool_conflict_does_not_expire_a_connector() {
        use std::io::{BufRead, BufReader, Write};
        for height in [0, 120] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("tcp://{}", listener.local_addr().unwrap());
            let outpoint = OutPoint {
                txid: Txid::from_byte_array([8; 32]),
                vout: 1,
            };
            let transaction = Transaction {
                version: bitcoin::transaction::Version(3),
                lock_time: bitcoin::absolute::LockTime::ZERO,
                input: vec![bitcoin::TxIn {
                    previous_output: outpoint,
                    ..Default::default()
                }],
                output: vec![],
            };
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut history_lookups = 0;
                loop {
                    let mut line = String::new();

                    if reader.read_line(&mut line).unwrap() == 0 {
                        break;
                    }

                    let request: Value = serde_json::from_str(&line).unwrap();
                    let response = match request["method"].as_str().unwrap() {
                        "server.version" => json!(["fixture", "1.4"]),
                        "blockchain.scripthash.listunspent" => json!([]),
                        "blockchain.scripthash.get_history" => {
                            history_lookups += 1;
                            json!([{"tx_hash":transaction.compute_txid().to_string(),"height":height}])
                        }
                        "blockchain.transaction.get" => {
                            json!(bitcoin::consensus::encode::serialize_hex(&transaction))
                        }
                        other => panic!("unexpected Electrum method {other}"),
                    };
                    writeln!(stream, "{}", json!({"id":request["id"],"result":response})).unwrap();
                }

                history_lookups
            });
            let electrum = bdk_electrum::electrum_client::Client::new(&url).unwrap();
            let mut spends = SpendCheck::default();
            assert_eq!(
                spends
                    .is_spent_in_block(&electrum, outpoint, &bitcoin::ScriptBuf::new())
                    .unwrap(),
                0 < height
            );
            assert!(!spends
                .is_spent_in_block(&electrum, OutPoint::new(outpoint.txid, 2), Script::new())
                .unwrap());
            drop(electrum);
            assert_eq!(server.join().unwrap(), 1);
        }
    }
}
