//! AgentToolContext — the execution context for tool runs.

use std::path::{Path, PathBuf};

/// The real tool execution context — holds workspace dir.
pub struct AgentToolContext {
    workspace_dir: PathBuf,
    home_dir: Option<PathBuf>,
    allowed_roots: Vec<PathBuf>,
    writable_roots: Vec<PathBuf>,
    bind_mounts: Vec<clawseed_api::tool_context::BindMount>,
    knowledge_namespace: String,
    image_attachments: Vec<clawseed_api::provider::ImageAttachment>,
    user_context: Option<clawseed_api::user_profile::UserContext>,
    turn_id: Option<String>,
    tool_call_id: Option<String>,
    media_admitter: Option<std::sync::Arc<dyn clawseed_api::media::MediaAdmitter>>,
    plugin_reload_hook: Option<std::sync::Arc<dyn clawseed_api::plugin_reload::PluginReloadHook>>,
    approval_requester:
        Option<std::sync::Arc<dyn clawseed_api::tool_context::ToolApprovalRequester>>,
}

impl AgentToolContext {
    pub(crate) fn with_knowledge_namespace(mut self, namespace: String) -> Self {
        self.knowledge_namespace = namespace;
        self
    }

    /// Bind the session's media admission for this tool run.
    ///
    /// Public so the gateway (and its integration tests) can inject a
    /// session-bound admitter when constructing a context directly.
    pub fn with_media_admitter(
        mut self,
        admitter: Option<std::sync::Arc<dyn clawseed_api::media::MediaAdmitter>>,
    ) -> Self {
        self.media_admitter = admitter;
        self
    }

    /// Bind the session's plugin hot reload for this tool run.
    pub fn with_plugin_reload_hook(
        mut self,
        hook: Option<std::sync::Arc<dyn clawseed_api::plugin_reload::PluginReloadHook>>,
    ) -> Self {
        self.plugin_reload_hook = hook;
        self
    }

    /// Bind interactive approval prompting for consent-gated tools.
    pub fn with_approval_requester(
        mut self,
        requester: Option<std::sync::Arc<dyn clawseed_api::tool_context::ToolApprovalRequester>>,
    ) -> Self {
        self.approval_requester = requester;
        self
    }

    pub(crate) fn with_home_dir(mut self, home_dir: PathBuf) -> Self {
        self.home_dir = Some(home_dir);
        self
    }

    pub(crate) fn with_path_policy(
        mut self,
        allowed_roots: Vec<PathBuf>,
        writable_roots: Vec<PathBuf>,
        bind_mounts: Vec<clawseed_api::tool_context::BindMount>,
    ) -> Self {
        self.allowed_roots = allowed_roots;
        self.writable_roots = writable_roots;
        self.bind_mounts = bind_mounts;
        self
    }

    pub fn new(
        workspace_dir: PathBuf,
        user_context: Option<clawseed_api::user_profile::UserContext>,
        turn_id: Option<String>,
        tool_call_id: Option<String>,
        image_attachments: Vec<clawseed_api::provider::ImageAttachment>,
    ) -> Self {
        Self {
            workspace_dir,
            home_dir: None,
            allowed_roots: Vec::new(),
            writable_roots: Vec::new(),
            bind_mounts: Vec::new(),
            knowledge_namespace: "default".into(),
            image_attachments,
            user_context,
            turn_id,
            tool_call_id,
            media_admitter: None,
            plugin_reload_hook: None,
            approval_requester: None,
        }
    }
}

impl clawseed_api::tool_context::ToolContext for AgentToolContext {
    fn workspace_dir(&self) -> &Path {
        &self.workspace_dir
    }

    fn home_dir(&self) -> &Path {
        self.home_dir.as_deref().unwrap_or(&self.workspace_dir)
    }

    fn allowed_roots(&self) -> &[PathBuf] {
        &self.allowed_roots
    }

    fn writable_roots(&self) -> &[PathBuf] {
        &self.writable_roots
    }

    fn bind_mounts(&self) -> &[clawseed_api::tool_context::BindMount] {
        &self.bind_mounts
    }

    fn user_context(&self) -> Option<&clawseed_api::user_profile::UserContext> {
        self.user_context.as_ref()
    }

    fn knowledge_namespace(&self) -> &str {
        &self.knowledge_namespace
    }

    fn turn_id(&self) -> Option<&str> {
        self.turn_id.as_deref()
    }

    fn tool_call_id(&self) -> Option<&str> {
        self.tool_call_id.as_deref()
    }

    fn image_attachments(&self) -> &[clawseed_api::provider::ImageAttachment] {
        &self.image_attachments
    }

    fn media_admitter(&self) -> Option<std::sync::Arc<dyn clawseed_api::media::MediaAdmitter>> {
        self.media_admitter.clone()
    }

    fn plugin_reload_hook(
        &self,
    ) -> Option<std::sync::Arc<dyn clawseed_api::plugin_reload::PluginReloadHook>> {
        self.plugin_reload_hook.clone()
    }

    fn approval_requester(
        &self,
    ) -> Option<std::sync::Arc<dyn clawseed_api::tool_context::ToolApprovalRequester>> {
        self.approval_requester.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawseed_api::tool_context::ToolContext;

    #[test]
    fn workspace_dir_returns_correct_path() {
        let ctx = AgentToolContext::new(PathBuf::from("/workspace"), None, None, None, Vec::new());
        assert_eq!(ctx.workspace_dir(), Path::new("/workspace"));
    }
}
