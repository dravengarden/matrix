//! Read-only workspace-extension adapter of the Machine, protocol 81.
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceResourceFilter {
    pub value: String,
    pub label: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceReviewKind {
    PullRequest,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub root: String,
    pub operation: Operation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Operation {
    Inventory,
    Read {
        identity: Identity,
        remote: String,
        view: String,
        #[serde(default)]
        item: Option<String>,
        #[serde(default)]
        filter: Option<String>,
        #[serde(default = "first_page")]
        page: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review: Option<Box<ReviewRead>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        discovery: Option<Box<PullDiscovery>>,
    },
}

fn first_page() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Identity {
    pub plugin_id: String,
    pub plugin_version: String,
    pub generation_digest: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Extension {
    pub identity: Identity,
    pub label: String,
    pub description: String,
    pub views: Vec<View>,
    pub available: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct View {
    pub id: String,
    pub label: String,
    pub filters: Vec<WorkspaceResourceFilter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<WorkspaceReviewKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewRead {
    pub repository_id: Option<String>,
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
}

/// Closed discovery filters; no arbitrary CLI arguments or GitHub search syntax.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullDiscovery {
    pub relation: String,
    pub state: String,
    pub current_repository: bool,
    pub account: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullSummary {
    pub number: String,
    pub title: String,
    pub repository: String,
    pub url: String,
    pub author: String,
    pub state: String,
    pub draft: bool,
    pub updated_at: String,
    /// Only the `branches` relation reports where a pull request comes from
    /// and merges into; every other relation omits all three.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_branch: Option<String>,
    /// `owner/repository` of the head branch; absent once a fork is deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: String,
    pub additions: u64,
    pub deletions: u64,
    pub patch: Option<String>,
    pub limited: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewPage {
    pub repository_id: String,
    pub number: String,
    pub title: String,
    pub url: String,
    pub state: String,
    pub head: String,
    pub base: String,
    pub revision: String,
    pub total_files: u64,
    pub files: Vec<ReviewFile>,
    pub next_page: Option<u32>,
    pub limited: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Remote {
    pub name: String,
    pub host: String,
    pub owner: String,
    pub repository: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Resource {
    pub id: String,
    pub title: String,
    pub url: Option<String>,
    pub body: Option<String>,
    pub body_truncated: bool,
    pub state: Option<String>,
    pub updated_at: Option<String>,
    pub metadata: Vec<Metadata>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Response {
    Inventory {
        extensions: Vec<Extension>,
        remotes: Vec<Remote>,
    },
    Page {
        items: Vec<Resource>,
        #[serde(rename = "nextPage")]
        next_page: Option<u32>,
    },
    Detail {
        item: Resource,
    },
    Review {
        review: ReviewPage,
    },
    Pulls {
        account: String,
        items: Vec<PullSummary>,
        total: u64,
        incomplete: bool,
        #[serde(rename = "nextPage")]
        next_page: Option<u32>,
    },
    Unavailable {
        code: Failure,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    MachineUnavailable,
    ExtensionChanged,
    DependencyUnavailable,
    RepositoryUnavailable,
    ConnectionUnavailable,
    RequestFailed,
    Busy,
    InvalidRequest,
    ReviewChanged,
    ReviewUnavailable,
}
