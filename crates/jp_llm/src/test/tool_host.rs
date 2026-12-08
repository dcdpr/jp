//! A stub MCP server that answers an agent's tool calls while it is recorded.
//!
//! A route served through an agent (Claude Code) executes tool calls itself,
//! through the MCP endpoint in the query's context, rather than handing them
//! back to JP.
//! Recording such a route needs a server at that endpoint which lists the
//! query's tools and answers every call.
//! A replay never reaches it: the recording holds the agent's side of the
//! exchange, results included, so a replay points the agent at [`UNREACHABLE`].
//!
//! The server speaks the simplest form of MCP's Streamable HTTP transport:
//! every request carries one JSON-RPC message and gets one JSON body back.

use std::sync::Arc;

use jp_tool::ToolDefinition;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
    net::{TcpListener, TcpStream},
};
use url::Url;

/// An endpoint nothing listens on, for a replay whose agent never calls it.
pub(crate) const UNREACHABLE: &str = "http://127.0.0.1:1/mcp";

/// What a tool call is answered with, given the name of the tool called.
///
/// `Err` is reported to the agent as a failed call.
pub(crate) type Answer = Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

/// Serve `tools` on a loopback port, answering every call with `answer`.
///
/// The server runs until the process exits.
///
/// # Panics
///
/// Panics when no loopback port can be bound.
pub(crate) async fn start(tools: &[ToolDefinition], answer: Answer) -> Url {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback port for the tool host");
    let url = format!("http://{}/mcp", listener.local_addr().unwrap())
        .parse()
        .expect("a loopback URL");

    let tools: Arc<[Value]> = tools
        .iter()
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.docs.schema_description().unwrap_or_default(),
                "inputSchema": tool.parameters,
            })
        })
        .collect();

    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            tokio::spawn(serve(client, tools.clone(), answer.clone()));
        }
    });

    url
}

async fn serve(client: TcpStream, tools: Arc<[Value]>, answer: Answer) {
    let mut client = BufReader::new(client);
    while let Some((_, body)) = read_request(&mut client).await {
        let response = match serde_json::from_slice::<Value>(&body) {
            Ok(message) => match reply(&message, &tools, &answer) {
                Some(reply) => http("200 OK", &reply.to_string()),
                // A JSON-RPC notification takes an empty `202`.
                None => http("202 Accepted", ""),
            },
            // Anything that is not a JSON-RPC message, such as a `GET` opening
            // a server-sent event stream, is refused.
            Err(_) => http("405 Method Not Allowed", ""),
        };
        if client.write_all(response.as_bytes()).await.is_err() {
            return;
        }
    }
}

/// The JSON-RPC response to an MCP request, or `None` for a notification.
fn reply(message: &Value, tools: &[Value], answer: &Answer) -> Option<Value> {
    let id = message.get("id")?;
    let result = match message["method"].as_str()? {
        "initialize" => json!({
            "protocolVersion": message["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "jp", "version": "0.0.0"},
        }),
        "tools/list" => json!({ "tools": tools }),
        "tools/call" => {
            let name = message["params"]["name"].as_str().unwrap_or_default();
            let (text, is_error) = match answer(name) {
                Ok(text) => (text, false),
                Err(text) => (text, true),
            };
            json!({"content": [{"type": "text", "text": text}], "isError": is_error})
        }
        // `ping`, and any method a test has no reason to answer.
        _ => json!({}),
    };

    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

fn http(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// Read the request line and body of one HTTP/1.1 request, or `None` at the end
/// of the stream.
pub(crate) async fn read_request(stream: &mut BufReader<TcpStream>) -> Option<(String, Vec<u8>)> {
    let mut first = String::new();
    let mut body_size = 0_usize;
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if first.is_empty() {
            first = line.to_owned();
            continue;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            body_size = value.trim().parse().ok()?;
        }
    }

    let mut body = vec![0; body_size];
    stream.read_exact(&mut body).await.ok()?;
    Some((first, body))
}
