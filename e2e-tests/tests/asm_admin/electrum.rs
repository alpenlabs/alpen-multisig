//! Serve the Admin Wallet's Electrum requests from the harness node.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use bitcoin::{
    consensus::encode::{deserialize_hex, serialize_hex},
    hashes::{sha256, Hash},
    merkle_tree::calculate_root,
    Block, OutPoint, Script, Transaction, Txid,
};
use bitcoind_async_client::{
    traits::{Broadcaster, Reader},
    Client,
};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};

pub struct Broadcast {
    pub txid: String,
    pub started: std::time::Instant,
    pub error: Option<String>,
}

// The node opens a connection per request. Without this cache a test run uses up the
// local ports. No flow replaces a block.
struct Chain {
    client: Arc<Client>,
    blocks: tokio::sync::Mutex<HashMap<u64, Arc<Block>>>,
}

impl Chain {
    async fn block(&self, height: u64) -> anyhow::Result<Arc<Block>> {
        let mut blocks = self.blocks.lock().await;

        if let Some(block) = blocks.get(&height) {
            return Ok(block.clone());
        }

        let block = Arc::new(self.client.get_block_at(height).await?);
        blocks.insert(height, block.clone());

        Ok(block)
    }

    async fn header(&self, height: u64) -> anyhow::Result<String> {
        Ok(serialize_hex(&self.block(height).await?.header))
    }
}

pub async fn start(
    client: Arc<Client>,
    genesis: u64,
) -> (String, mpsc::UnboundedReceiver<Broadcast>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    // Before the first deposit, only the miner's large filler transactions can be present.
    let filler: HashSet<_> = client
        .get_raw_mempool()
        .await
        .unwrap()
        .0
        .into_iter()
        .collect();
    let filler = Arc::new(filler);
    let chain = Arc::new(Chain {
        client,
        blocks: Default::default(),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let chain = chain.clone();
            let sender = sender.clone();
            let filler = filler.clone();
            tokio::spawn(async move {
                serve(socket, &chain, genesis, &filler, &sender)
                    .await
                    .unwrap();
            });
        }
    });

    (format!("tcp://{address}"), receiver)
}

// Forward every request except the history of one script, and hang up on that one.
pub async fn without_history(url: String, script: &Script) -> String {
    hang_up(url, script_hash(script), false).await
}

// Forward every request, but hang up instead of answering a broadcast.
pub async fn without_broadcast_answers(url: String) -> String {
    hang_up(url, "blockchain.transaction.broadcast".into(), true).await
}

async fn hang_up(url: String, unanswered: String, delivers: bool) -> String {
    let upstream = url.trim_start_matches("tcp://").to_owned();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut server = TcpStream::connect(&upstream).await.unwrap();
            let unanswered = unanswered.clone();
            tokio::spawn(async move {
                let (reader, mut writer) = socket.split();
                let (answers, mut requests) = server.split();
                let mut lines = BufReader::new(reader).lines();
                let mut answers = BufReader::new(answers).lines();

                while let Some(line) = lines.next_line().await? {
                    let hangs_up = line.contains(&unanswered);

                    if hangs_up && !delivers {
                        break;
                    }

                    requests.write_all(format!("{line}\n").as_bytes()).await?;
                    let answer = answers.next_line().await?.unwrap();

                    if hangs_up {
                        break;
                    }

                    writer.write_all(format!("{answer}\n").as_bytes()).await?;
                }

                std::io::Result::Ok(())
            });
        }
    });

    format!("tcp://{address}")
}

fn script_hash(script: &Script) -> String {
    let mut hash = sha256::Hash::hash(script.as_bytes()).to_byte_array();
    hash.reverse();

    hex::encode(hash)
}

async fn serve(
    mut socket: TcpStream,
    chain: &Chain,
    genesis: u64,
    filler: &HashSet<Txid>,
    sender: &mpsc::UnboundedSender<Broadcast>,
) -> anyhow::Result<()> {
    let client = &chain.client;
    socket.set_nodelay(true)?;
    let (reader, mut writer) = socket.split();
    let mut lines = BufReader::new(reader).lines();
    let tip = client.get_block_count().await?;
    let mut history = None;

    while let Some(line) = lines.next_line().await? {
        let request: Value = serde_json::from_str(&line)?;
        let params = &request["params"];
        let first = &params[0];
        let result = match request["method"].as_str().unwrap() {
            "server.version" => json!(["regtest", "1.4"]),
            "blockchain.headers.subscribe" => {
                json!({"height":tip, "hex":chain.header(tip).await?})
            }
            "blockchain.block.header" => {
                json!(chain.header(first.as_u64().unwrap()).await?)
            }
            "blockchain.block.headers" => {
                let start = first.as_u64().unwrap();
                let count = params[1].as_u64().unwrap();
                let mut headers = String::new();

                for height in start..start + count {
                    headers.push_str(&chain.header(height).await?);
                }

                json!({"count":count, "hex":headers, "max":count})
            }
            "blockchain.scripthash.get_history" => {
                if history.is_none() {
                    history = Some(script_history(chain, genesis, tip, filler).await?);
                }

                json!(history
                    .as_ref()
                    .unwrap()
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
                let block = chain.block(height).await?;
                proof(&block, height, first.as_str().unwrap().parse()?)
            }
            "blockchain.transaction.broadcast" => {
                let transaction = deserialize_hex(first.as_str().unwrap())?;
                let started = std::time::Instant::now();
                let result = client.send_raw_transaction(&transaction, None).await;
                let _ = sender.send(Broadcast {
                    txid: transaction.compute_txid().to_string(),
                    started,
                    error: result.as_ref().err().map(ToString::to_string),
                });

                match result {
                    Ok(txid) => json!(txid),
                    Err(error) => {
                        let response = json!({"jsonrpc":"2.0", "id":request["id"],
                            "error":{"code":1, "message":error.to_string()}});
                        writer.write_all(format!("{response}\n").as_bytes()).await?;

                        continue;
                    }
                }
            }
            _ => anyhow::bail!("unexpected Electrum request {request}"),
        };
        let response = json!({"jsonrpc":"2.0", "id":request["id"], "result":result});
        writer.write_all(format!("{response}\n").as_bytes()).await?;
    }

    Ok(())
}

async fn script_history(
    chain: &Chain,
    genesis: u64,
    tip: u64,
    filler: &HashSet<Txid>,
) -> anyhow::Result<HashMap<String, Vec<Value>>> {
    let client = &chain.client;
    let mut history = HashMap::<String, Vec<Value>>::new();
    let mut outputs = HashMap::new();
    let mut index = |transaction: Transaction, height: i64| -> anyhow::Result<()> {
        let txid = transaction.compute_txid();
        let mut scripts = HashSet::new();

        for input in transaction.input {
            if let Some(script) = outputs.remove(&input.previous_output) {
                scripts.insert(script);
            }
        }

        for (position, output) in transaction.output.iter().enumerate() {
            let script = script_hash(&output.script_pubkey);
            outputs.insert(OutPoint::new(txid, position.try_into()?), script.clone());
            scripts.insert(script);
        }

        for script in scripts {
            history
                .entry(script)
                .or_default()
                .push(json!({"tx_hash":txid, "height":height}));
        }

        Ok(())
    };

    // Only the harness miner owned coins at genesis.
    for height in genesis + 1..=tip {
        for transaction in chain.block(height).await?.txdata.iter().cloned() {
            index(transaction, height.try_into()?)?;
        }
    }

    // Parents must be indexed before their spends. Electrum uses -1 for
    // transactions with unconfirmed parents and 0 for other mempool entries.
    let mut mempool: Vec<_> = client
        .get_raw_mempool_verbose()
        .await?
        .0
        .into_iter()
        .collect();
    mempool.sort_by_key(|(_, entry)| entry.ancestor_count);

    for (txid, entry) in mempool {
        if filler.contains(&txid) {
            continue;
        }

        let transaction = client.get_raw_transaction_verbosity_zero(&txid).await?.0;
        index(transaction, if entry.depends.is_empty() { 0 } else { -1 })?;
    }

    Ok(history)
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
