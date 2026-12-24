//! HTTP client of the acceptance harness (contract 2.17, task Q-02).
//!
//! Built on the `hyper-util` legacy client with `Full<Bytes>` bodies. It follows no redirect, keeps
//! no cookie jar, and opens a new connection per request (`pool_max_idle_per_host(0)`), so a
//! restarted server never meets a stale pooled connection. A `Host` the test sets is kept as is.
//! The one cookie it keeps is the last `wb_session` value, and it sends that back unless the test
//! sets its own `Cookie` header.

use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::Duration;

use bytes::Bytes;
use http::header::{COOKIE, HOST, ORIGIN, SET_COOKIE};
use http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, Uri};
use http_body_util::{BodyExt, Full};
use hyper_util::client::legacy::Client as HyperClient;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;

use super::scan::Seeds;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Client {
    http: HyperClient<HttpConnector, Full<Bytes>>,
    addr: SocketAddr,
    host: String,
    origin: String,
    session: Mutex<Option<String>>,
    seeds: Seeds,
}

/// What the server answered. Headers are raw: several `Set-Cookie` lines stay several lines.
pub struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    /// Every `Set-Cookie` header, raw.
    pub fn set_cookies(&self) -> Vec<&str> {
        self.headers
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect()
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| {
            panic!(
                "status {}: the body ({} bytes) is not JSON: {e}",
                self.status.as_u16(),
                self.body.len()
            )
        })
    }
}

/// One request under construction. `send` runs it.
pub struct Req<'a> {
    client: &'a Client,
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    removed: Vec<String>,
    body: Vec<u8>,
    timeout: Duration,
}

impl Client {
    /// `addr` is where the TCP connection goes (loopback). `public_url` decides the `Host` and
    /// `Origin` a browser would send: `http://127.0.0.1:<port>` locally, `https://wb.test` for the
    /// hosted form of 3B-28 (TLS is the edge proxy's job, so the bytes still go over plain HTTP).
    pub fn new(addr: SocketAddr, public_url: &str, seeds: Seeds) -> Client {
        let uri: Uri = public_url
            .parse()
            .unwrap_or_else(|_| panic!("Client: public URL `{public_url}` does not parse"));
        let scheme = uri
            .scheme_str()
            .expect("Client: the public URL has a scheme");
        let host = uri
            .authority()
            .expect("Client: the public URL has a host")
            .to_string();
        Client {
            http: HyperClient::builder(TokioExecutor::new())
                .pool_max_idle_per_host(0)
                .build_http(),
            addr,
            origin: format!("{scheme}://{host}"),
            host,
            session: Mutex::new(None),
            seeds,
        }
    }

    pub fn request(&self, method: &str, path: &str) -> Req<'_> {
        Req {
            client: self,
            method: method.to_string(),
            path: path.to_string(),
            headers: Vec::new(),
            removed: Vec::new(),
            body: Vec::new(),
            timeout: REQUEST_TIMEOUT,
        }
    }

    pub fn get(&self, path: &str) -> Req<'_> {
        self.request("GET", path)
    }

    pub fn post(&self, path: &str) -> Req<'_> {
        self.request("POST", path)
    }

    /// The last `wb_session` value the server set (empty clears it).
    pub fn session(&self) -> Option<String> {
        self.session.lock().unwrap().clone()
    }

    pub fn set_session(&self, value: Option<&str>) {
        *self.session.lock().unwrap() = value.map(str::to_string);
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }
}

impl<'a> Req<'a> {
    /// For an answer that waits for a time limit of the server.
    pub fn timeout(mut self, limit: Duration) -> Self {
        self.timeout = limit;
        self
    }

    /// Adds a header, or replaces the default of that name (`Host`, `Origin`, `Cookie`).
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    /// Drops a header the client would add by default (for example `Origin` on a POST, 3B checks).
    pub fn without(mut self, name: &str) -> Self {
        self.removed.push(name.to_ascii_lowercase());
        self
    }

    /// Raw body bytes, no content type.
    pub fn body(mut self, bytes: &[u8]) -> Self {
        self.body = bytes.to_vec();
        self
    }

    /// A JSON body with `Content-Type: application/json`.
    pub fn json(mut self, value: &serde_json::Value) -> Self {
        self.body = serde_json::to_vec(value).unwrap();
        self.headers
            .push(("content-type".to_string(), "application/json".to_string()));
        self
    }

    /// Sends the request; a transport failure or a timeout panics (a test never expects one).
    pub async fn send(self) -> Response {
        let what = format!("{} {}", self.method, self.path);
        self.try_send()
            .await
            .unwrap_or_else(|why| panic!("{what}: {why}"))
    }

    pub async fn try_send(self) -> Result<Response, String> {
        let client = self.client;
        let method = Method::from_bytes(self.method.as_bytes())
            .map_err(|_| format!("`{}` is not an HTTP method", self.method))?;
        let uri: Uri = format!("http://{}{}", client.addr, self.path)
            .parse()
            .map_err(|_| format!("`{}` is not a request path", self.path))?;

        let mut headers: Vec<(String, String)> = Vec::new();
        let given = |name: &str| {
            self.headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case(name))
        };
        let dropped = |name: &str| self.removed.iter().any(|r| r == name);
        if !given("host") && !dropped("host") {
            headers.push((HOST.to_string(), client.host.clone()));
        }
        // A browser sends `Origin` on every request that is not a same-origin GET or HEAD.
        if method != Method::GET && method != Method::HEAD && !given("origin") && !dropped("origin")
        {
            headers.push((ORIGIN.to_string(), client.origin.clone()));
        }
        if !given("cookie")
            && !dropped("cookie")
            && let Some(value) = client.session()
        {
            headers.push((COOKIE.to_string(), format!("wb_session={value}")));
        }
        headers.extend(self.headers.iter().cloned());

        let mut builder = Request::builder().method(method).uri(uri);
        for (name, value) in &headers {
            let n = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| format!("`{name}` is not a header name"))?;
            let v = HeaderValue::from_str(value)
                .map_err(|_| format!("the value of header `{name}` is not valid"))?;
            builder = builder.header(n, v);
        }
        let request = builder
            .body(Full::new(Bytes::from(self.body)))
            .map_err(|e| format!("cannot build the request: {e}"))?;

        let exchange = async {
            let response = client
                .http
                .request(request)
                .await
                .map_err(|e| e.to_string())?;
            let (parts, body) = response.into_parts();
            let body = body.collect().await.map_err(|e| e.to_string())?.to_bytes();
            Ok::<_, String>(Response {
                status: parts.status,
                headers: parts.headers,
                body,
            })
        };
        let response = tokio::time::timeout(self.timeout, exchange)
            .await
            .map_err(|_| format!("no answer within {} s", self.timeout.as_secs()))??;
        client.remember_session(&response);
        Ok(response)
    }
}

impl Client {
    /// Keeps the last `wb_session` value; an empty value (logout) forgets it. Every value is a seed.
    fn remember_session(&self, response: &Response) {
        for line in response.set_cookies() {
            let pair = line.split(';').next().unwrap_or("");
            if let Some(("wb_session", value)) = pair.split_once('=') {
                let value = value.trim();
                if value.is_empty() {
                    *self.session.lock().unwrap() = None;
                } else {
                    self.seeds.add_if_scannable("session cookie", value);
                    *self.session.lock().unwrap() = Some(value.to_string());
                }
            }
        }
    }
}
