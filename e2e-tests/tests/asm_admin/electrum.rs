//! Serve the Admin Wallet's Electrum requests from the harness node. The tests mine
//! every deposit and pair before the next wallet sync, so only confirmed history is needed.

use std::{collections::HashMap, sync::Arc};

use bitcoin::{
    consensus::encode::{deserialize_hex, serialize_hex},
    hashes::{sha256, Hash},
    merkle_tree::calculate_root,
    Block, OutPoint, Txid,
};
use bitcoind_async_client::{
    traits::{Broadcaster, Reader},
    Client,
};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

pub async fn start(client: Arc<Client>, genesis: u64) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let client = client.clone();
            tokio::spawn(async move {
                serve(socket, &client, genesis).await.unwrap();
            });
        }
    });

    format!("tcp://{address}")
}

async fn serve(mut socket: TcpStream, client: &Client, genesis: u64) -> anyhow::Result<()> {
    socket.set_nodelay(true)?;
    let (reader, mut writer) = socket.split();
    let mut lines = BufReader::new(reader).lines();
    let mut history = HashMap::<String, Vec<Value>>::new();
    let mut outputs = HashMap::new();
    let tip = client.get_block_count().await?;

    // Only the harness miner owned coins at genesis. Index deposits and spends since then.
    for height in genesis + 1..=tip {
        for transaction in client.get_block_at(height).await?.txdata {
            let txid = transaction.compute_txid();
            let entry = json!({"tx_hash":txid, "height":height});

            for input in transaction.input {
                if let Some(script) = outputs.remove(&input.previous_output) {
                    history.entry(script).or_default().push(entry.clone());
                }
            }

            for (index, output) in transaction.output.iter().enumerate() {
                let mut hash = sha256::Hash::hash(output.script_pubkey.as_bytes()).to_byte_array();
                hash.reverse();
                let script = hex::encode(hash);
                outputs.insert(OutPoint::new(txid, index.try_into()?), script.clone());
                history.entry(script).or_default().push(entry.clone());
            }
        }
    }

    while let Some(line) = lines.next_line().await? {
        let request: Value = serde_json::from_str(&line)?;
        let params = &request["params"];
        let first = &params[0];
        let result = match request["method"].as_str().unwrap() {
            "server.version" => json!(["regtest", "1.4"]),
            "blockchain.headers.subscribe" => {
                json!({"height":tip, "hex":serialize_hex(&client.get_block_header_at(tip).await?)})
            }
            "blockchain.block.header" => {
                json!(serialize_hex(
                    &client.get_block_header_at(first.as_u64().unwrap()).await?
                ))
            }
            "blockchain.block.headers" => {
                let start = first.as_u64().unwrap();
                let count = params[1].as_u64().unwrap();
                let mut headers = String::new();

                for height in start..start + count {
                    headers.push_str(&serialize_hex(&client.get_block_header_at(height).await?));
                }

                json!({"count":count, "hex":headers, "max":count})
            }
            "blockchain.scripthash.get_history" => {
                json!(history
                    .get(first.as_str().unwrap())
                    .map(Vec::as_slice)
                    .unwrap_or_default())
            }
            "blockchain.transaction.get" => {
                let txid = first.as_str().unwrap().parse()?;
                json!(serialize_hex(
                    &client.get_raw_transaction_verbosity_zero(&txid).await?.0
                ))
            }
            "blockchain.transaction.get_merkle" => {
                let height = params[1].as_u64().unwrap();
                let block = client.get_block_at(height).await?;
                proof(&block, height, first.as_str().unwrap().parse()?)
            }
            "blockchain.transaction.broadcast" => {
                let transaction = deserialize_hex(first.as_str().unwrap())?;
                json!(client.send_raw_transaction(&transaction, None).await?)
            }
            _ => anyhow::bail!("unexpected Electrum request {request}"),
        };
        let response = json!({"jsonrpc":"2.0", "id":request["id"], "result":result});
        writer.write_all(format!("{response}\n").as_bytes()).await?;
    }

    Ok(())
}

fn proof(block: &Block, height: u64, txid: Txid) -> Value {
    let mut level: Vec<_> = block
        .txdata
        .iter()
        .map(|transaction| transaction.compute_txid())
        .collect();
    let position = level.iter().position(|id| *id == txid).unwrap();
    let mut index = position;
    let mut branch = Vec::new();

    while 1 < level.len() {
        if level.len() % 2 == 1 {
            level.push(*level.last().unwrap());
        }

        branch.push(level[index ^ 1]);
        level = level
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| calculate_root(pair.iter().copied()).unwrap())
            .collect();
        index /= 2;
    }

    json!({"block_height":height, "pos":position, "merkle":branch})
}
