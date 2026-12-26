use std::sync::OnceLock;

use anyhow::Result;
use rmcp::model::{CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult, PaginatedRequestParams, ServerConfig};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler};

use crate::{fts, store, tools};

/// Stands in while Mail's files cannot be read. A server that exits shows up in the client only as
/// "could not start"; this one answers every call with the reason and works once access is given.
pub struct Waiting {
    ready: OnceLock<tools::Server>,
}

impl Waiting {
    pub fn new() -> Waiting {
        Waiting { ready: OnceLock::new() }
    }

    fn server(&self) -> Result<&tools::Server> {
        if let Some(s) = self.ready.get() {
            return Ok(s);
        }
        let new = tools::Server::new(store::Store::open()?, fts::Index::open()?);
        Ok(self.ready.get_or_init(|| {
            new.warm_up();
            new
        }))
    }
}

impl ServerHandler for Waiting {
    fn get_info(&self) -> ServerConfig {
        tools::server_info()
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult { tools: tools::available(), ..Default::default() })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        match self.server() {
            Ok(s) => s.call_tool(request, context).await,
            Err(e) => Ok(CallToolResponse::Complete(CallToolResult::error(vec![ContentBlock::text(format!("{e:#}"))]))),
        }
    }
}
