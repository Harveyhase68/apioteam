//! What all services on the web have in common.

use super::provider::*;
use futures_util::TryStreamExt;
use reqwest::{Client, Method, RequestBuilder, Response, Url, header};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

const PATIENCE: Duration = Duration::from_secs(60);
/// Bytes in a second. An upload that is slower than this is given up.
const SLOWEST: u64 = 20_000;

/// The limit for reading also runs while a request is being sent. Large
/// uploads would never finish with it, so they have a client of their own.
pub struct Web {
    reading: Client,
    writing: Client,
}

impl Web {
    pub fn new() -> Result<Self> {
        Self::with_patience(PATIENCE)
    }

    fn with_patience(patience: Duration) -> Result<Self> {
        let client = || Client::builder().user_agent("ApiOTeam").connect_timeout(Duration::from_secs(20));
        let unexpected = |error: reqwest::Error| ProviderError::Unexpected(error.to_string());
        Ok(Self {
            reading: client().read_timeout(patience).build().map_err(unexpected)?,
            writing: client().build().map_err(unexpected)?,
        })
    }

    pub fn reading(&self, method: Method, url: Url) -> RequestBuilder {
        self.reading.request(method, url)
    }

    /// For everything that sends contents.
    pub fn writing(&self, method: Method, url: Url) -> RequestBuilder {
        self.writing.request(method, url)
    }
}

/// Refuses addresses to which a token would be sent readably.
pub fn safe_address(address: &str) -> Result<Url> {
    let url = Url::parse(address).map_err(|error| ProviderError::Unexpected(error.to_string()))?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if url.scheme() != "https" && !local {
        return Err(ProviderError::Forbidden("a token is only sent over https".into()));
    }
    Ok(url)
}

#[allow(clippy::needless_pass_by_value)]
pub fn network(error: reqwest::Error) -> ProviderError {
    let mut text = error.to_string();
    let mut source = std::error::Error::source(&error);
    while let Some(cause) = source {
        text = cause.to_string();
        source = cause.source();
    }
    ProviderError::Network(text)
}

pub async fn attempt(request: RequestBuilder) -> Result<Response> {
    let failed = |error: reqwest::Error| network(error.without_url());
    let (client, request) = request.build_split();
    let mut request = request.map_err(failed)?;
    if let Some(body) = request.body() {
        let length = request.headers().get(header::CONTENT_LENGTH).and_then(|value| value.to_str().ok());
        let size = body.as_bytes().map(|bytes| bytes.len() as u64);
        let size = size.or_else(|| length?.parse().ok()).unwrap_or(0);
        request.timeout_mut().get_or_insert(PATIENCE + Duration::from_secs(size / SLOWEST));
    }
    client.execute(request).await.map_err(failed)
}

pub async fn copy(response: Response, target: Target<'_>) -> Result<()> {
    let mut stream = response.bytes_stream();
    while let Some(part) = stream.try_next().await.map_err(network)? {
        target.write_all(&part).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn slow_uploads_are_not_given_up() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    let mut data = [0; 1024];
                    let _ = socket.read(&mut data).await;
                    let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await;
                });
            }
        });
        let web = Web::with_patience(Duration::from_millis(300)).unwrap();
        assert!(attempt(web.reading(Method::GET, url.clone())).await.is_err());
        assert!(attempt(web.writing(Method::POST, url).body("contents")).await.is_ok());
    }
}
