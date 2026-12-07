//! MCP tools that run queries. Tools are added in a later slice.

use rmcp::tool_router;

use super::SeleneMcp;

#[tool_router(router = query_router, vis = "pub(crate)", allow_empty)]
impl SeleneMcp {}
