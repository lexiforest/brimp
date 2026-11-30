use async_trait::async_trait;
use http::{Method, StatusCode};
use thiserror::Error;

use super::{HeaderList, ResourceStreamCallback, ResourceStreamEvent, ResourceStreamHandle};

#[derive(Debug, Clone)]
pub struct ResourceRequest {
    pub request_id: Option<u64>,
    pub max_response_bytes: Option<usize>,
    pub resource_type: Option<String>,
    pub proxy_options: super::ProxyOptions,
    pub resolved_proxy: Option<std::sync::Arc<super::ProxySelection>>,
    pub method: Method,
    pub url: String,
    pub headers: HeaderList,
    pub body: Option<Vec<u8>>,
    pub auth: Vec<HttpCredentials>,
    /// Per-request impersonation target override for the Rust network engine.
    pub impersonation: Option<String>,
}

#[derive(Clone)]
pub struct HttpCredentials {
    pub username: String,
    pub password: String,
    pub proxy: bool,
}

impl std::fmt::Debug for HttpCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpCredentials")
            .field("proxy", &self.proxy)
            .finish_non_exhaustive()
    }
}
impl ResourceRequest {
    pub fn new(method: Method, url: impl Into<String>) -> Self {
        Self {
            request_id: None,
            max_response_bytes: None,
            resource_type: None,
            proxy_options: Default::default(),
            resolved_proxy: None,
            method,
            url: url.into(),
            headers: HeaderList::new(),
            body: None,
            auth: Vec::new(),
            impersonation: None,
        }
    }
    pub fn get(url: impl Into<String>) -> Self {
        Self::new(Method::GET, url)
    }
}
#[derive(Debug, Clone)]
pub struct ResourceResponse {
    pub status: StatusCode,
    pub headers: HeaderList,
    pub body: Vec<u8>,
    pub effective_url: String,
    pub metadata: ResponseMetadata,
}

#[derive(Clone, Debug, Default)]
pub struct ResponseMetadata {
    pub http_version: Option<String>,
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
    pub header_bytes: u64,
}

#[derive(Debug, Error, Clone, serde::Serialize, serde::Deserialize)]
pub enum NetworkError {
    #[error("resource transfer failed: {message}")]
    Transfer {
        code: u32,
        message: String,
        proxy_connect: bool,
        certificate_verify: bool,
    },
    #[error("impersonation failed: {message}")]
    Impersonation { code: u32, message: String },
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("invalid URL scheme: {0}")]
    InvalidSchema(String),
    #[error("invalid proxy URL: {0}")]
    InvalidProxyUrl(String),
    #[error("invalid header: {0}")]
    InvalidHeader(String),
    #[error("redirect limit of {0} exceeded")]
    TooManyRedirects(usize),
    #[error("request timed out")]
    Timeout,
    #[error("invalid resource request: {0}")]
    InvalidRequest(String),
    #[error("resource transfer failed: {0}")]
    Transport(String),
    #[error("resource response exceeded the {limit}-byte limit")]
    ResponseTooLarge { limit: usize },
    #[error("resource request was cancelled")]
    Cancelled,
    #[error("resource loader is shutting down")]
    Closed,
    #[error("resource queue is full")]
    QueueFull,
    #[error("failed to start resource worker: {0}")]
    WorkerStart(String),
}

pub type ResourceCallback = Box<dyn FnOnce(Result<ResourceResponse, NetworkError>) + Send>;

#[async_trait]
pub trait ResourceLoader: Send + Sync {
    fn prepare_request(&self, _request: &mut ResourceRequest) -> Result<(), NetworkError> {
        Ok(())
    }
    /// Records a response supplied by an engine subsystem without a transport request.
    fn observe_response(&self, _request: &ResourceRequest, _response: &ResourceResponse) {}

    async fn fetch(&self, request: ResourceRequest) -> Result<ResourceResponse, NetworkError>;

    /// Submits without adding a caller-owned coordination thread. Custom test
    /// loaders whose futures complete immediately can use this default.
    fn fetch_callback(
        &self,
        request: ResourceRequest,
        callback: ResourceCallback,
    ) -> Result<(), NetworkError> {
        use std::future::Future;
        use std::task::{Context, Poll, Waker};
        let mut future = Box::pin(self.fetch(request));
        match Future::poll(future.as_mut(), &mut Context::from_waker(Waker::noop())) {
            Poll::Ready(result) => {
                callback(result);
                Ok(())
            }
            Poll::Pending => Err(NetworkError::Transport(
                "this resource loader does not support callback submission".into(),
            )),
        }
    }

    fn fetch_stream_callback(
        &self,
        request: ResourceRequest,
        mut callback: ResourceStreamCallback,
    ) -> Result<ResourceStreamHandle, NetworkError> {
        let handle = ResourceStreamHandle::new();
        let callback_handle = handle.clone();
        self.fetch_callback(
            request,
            Box::new(move |result| match result {
                Ok(response) => {
                    super::stream::deliver_buffered(response, callback, callback_handle)
                }
                Err(error) => {
                    let _ = callback(ResourceStreamEvent::Error(error), &callback_handle);
                }
            }),
        )?;
        Ok(handle)
    }
}

impl From<String> for NetworkError {
    fn from(value: String) -> Self {
        Self::Transport(value)
    }
}

impl From<brimp_net::Error> for NetworkError {
    fn from(error: brimp_net::Error) -> Self {
        match error {
            brimp_net::Error::Transfer {
                code,
                message,
                proxy_connect,
                certificate_verify,
            } => Self::Transfer {
                code,
                message,
                proxy_connect,
                certificate_verify,
            },
            brimp_net::Error::Impersonation { code, message } => {
                Self::Impersonation { code, message }
            }
            brimp_net::Error::InvalidRequest(message) => Self::InvalidRequest(message),
            other => Self::Transport(other.to_string()),
        }
    }
}
