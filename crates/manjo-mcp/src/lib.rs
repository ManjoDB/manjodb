//! A read-only connection for AI agents: five tools over the Model Context Protocol
//! (plan §18.4), on a database that this program opens itself.
//!
//! **It is an experiment for one person on one machine** (T23 of M4). There is no
//! server, no token, and no log of who asked what. Whoever can start this program can
//! read everything in the database, and so can any agent it is given to.

mod reader;
mod tools;

use std::sync::Arc;

pub use reader::Reader;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt as _};
use serde_json::{Value as Json, json};
pub use tools::Tools;

/// The tools as an agent sees them, shared with other servers that offer them.
const DESCRIPTIONS: &str = include_str!("../../../spec/mcp/read-tools.json");

/// Talks to one client over standard input and output, until it leaves. Nothing else
/// may be written to standard output meanwhile.
///
/// # Errors
///
/// When the connection cannot be set up or ends badly.
pub fn serve(tools: Tools) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let runtime = runtime.map_err(|error| error.to_string())?;
    runtime.block_on(async {
        let server = Server(Arc::new(tools));
        let running = server.serve(rmcp::transport::stdio()).await;
        let running = running.map_err(|error| error.to_string())?;
        let ended = running.waiting().await;
        ended.map(drop).map_err(|error| error.to_string())
    })
}

struct Server(Arc<Tools>);

fn descriptions() -> Json {
    serde_json::from_str(DESCRIPTIONS).expect("a test reads the descriptions")
}

/// The tools as the protocol lists them.
fn list() -> Vec<Tool> {
    let all = descriptions();
    let text = |json: &Json| json.as_str().unwrap_or_default().to_owned();
    let object = |json: &Json| -> Arc<JsonObject> {
        Arc::new(json.as_object().cloned().unwrap_or_default())
    };
    let tools = all["tools"].as_array().into_iter().flatten();
    let tools = tools.map(|tool| {
        let mut input = tool["inputSchema"].clone();
        if input.to_string().contains("#/$defs/") {
            input["$defs"] = all["$defs"].clone();
        }
        let hints = ToolAnnotations::from_raw(
            Some(text(&tool["title"])),
            Some(true),
            Some(false),
            Some(true),
            Some(false),
        );
        Tool::new(
            text(&tool["name"]),
            text(&tool["description"]),
            object(&input),
        )
        .with_title(text(&tool["title"]))
        .with_raw_output_schema(object(&tool["outputSchema"]))
        .with_annotations(hints)
    });
    tools.collect()
}

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        info.server_info = Implementation::new("manjodb", env!("CARGO_PKG_VERSION"));
        info.instructions = descriptions()["instructions"].as_str().map(str::to_owned);
        info
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult {
            tools: list(),
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let given = Json::Object(request.arguments.unwrap_or_default());
        // There is one client, and the engine limits how long an answer takes.
        let Some(answer) = self.0.call(&request.name, &given) else {
            let message = format!("there is no tool `{}`", request.name);
            return Err(ErrorData::invalid_params(message, None));
        };
        let result = match answer {
            Ok(body) => CallToolResult::structured(body),
            // Not a protocol error, because the agent has to read it.
            Err(error) => {
                let body = json!({"error": error});
                CallToolResult::error(vec![ContentBlock::text(body.to_string())])
            }
        };
        Ok(result.into())
    }
}
