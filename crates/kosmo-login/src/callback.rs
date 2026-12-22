//! Waits on this machine for the browser to come back from a login page.

use std::{io, time::Duration};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::{sleep, timeout},
};

use crate::LoginError;

/// How long a person gets for the login page.
const PATIENCE: Duration = Duration::from_secs(15 * 60);
const MAX_REQUEST: usize = 32 * 1024;

pub struct Callback {
    listener: TcpListener,
    path: &'static str,
    port: u16,
}

/// What the login page sent along.
pub type Fields = Vec<(String, String)>;

impl Callback {
    /// Listens on the first of these ports that is free; 0 stands for any.
    pub async fn listen(ports: &[u16], path: &'static str) -> io::Result<Self> {
        let mut problem = io::Error::other("no port was given");
        for port in ports {
            match TcpListener::bind(("127.0.0.1", *port)).await {
                Ok(listener) => {
                    let port = listener.local_addr()?.port();
                    return Ok(Self { listener, path, port });
                }
                Err(error) => problem = error,
            }
        }
        Err(problem)
    }

    /// Where the login page has to send the browser.
    pub fn address(&self) -> String {
        format!("http://127.0.0.1:{}{}", self.port, self.path)
    }

    /// Waits for the answer that belongs to `state` and returns its fields.
    pub async fn wait(self, state: &str) -> Result<Fields, LoginError> {
        let (sender, mut answers) = mpsc::channel(1);
        let serve = async {
            loop {
                match self.listener.accept().await {
                    // Browsers open connections that they don't use, so none may hold up another.
                    Ok((stream, _)) => {
                        let (sender, state) = (sender.clone(), state.to_owned());
                        tokio::spawn(timeout(Duration::from_secs(10), serve(stream, self.path, state, sender)));
                    }
                    Err(_) => sleep(Duration::from_millis(100)).await,
                }
            }
        };
        let answer = tokio::select! {
            answer = answers.recv() => answer,
            () = sleep(PATIENCE) => None,
            () = serve => None,
        };
        let Some(answer) = answer else {
            return Err(LoginError::Unexpected("nobody finished the login in the browser".to_owned()));
        };
        // The page is sent before the program goes on and perhaps ends.
        sleep(Duration::from_millis(50)).await;
        Ok(answer)
    }

    /// Reads the address the browser ended up at, for people whose browser runs on another machine.
    pub fn pasted(address: &str, state: &str) -> Result<Fields, LoginError> {
        let fields = parse(address.trim());
        if field(&fields, "state") != Some(state) {
            return Err(LoginError::Unexpected("this address does not belong to this login".to_owned()));
        }
        Ok(fields)
    }
}

fn parse(target: &str) -> Fields {
    let query = target.split_once('?').map_or("", |(_, query)| query);
    let query = query.split('#').next().unwrap_or_default();
    form_urlencoded::parse(query.as_bytes()).into_owned().collect()
}

pub fn field<'a>(fields: &'a [(String, String)], name: &str) -> Option<&'a str> {
    fields.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_str())
}

/// The code to get tokens for, or why there is none.
pub fn code(fields: &[(String, String)]) -> Result<&str, LoginError> {
    if let Some(code) = field(fields, "error") {
        let message = field(fields, "error_description").unwrap_or(code);
        let message: String = message.chars().filter(|c| !c.is_control()).take(300).collect();
        return Err(LoginError::Refused {
            code: code.to_owned(),
            message: format!("the login was refused: {message}"),
        });
    }
    match field(fields, "code") {
        Some(code) if !code.is_empty() => Ok(code),
        _ => Err(LoginError::Unexpected("the login page sent no code".to_owned())),
    }
}

async fn serve(mut stream: TcpStream, path: &str, state: String, sender: mpsc::Sender<Fields>) -> io::Result<()> {
    let mut request = Vec::new();
    while !request.windows(4).any(|end| end == b"\r\n\r\n") && request.len() < MAX_REQUEST {
        if stream.read_buf(&mut request).await? == 0 {
            return Ok(());
        }
    }
    let request = String::from_utf8_lossy(&request);
    let mut words = request.split(' ');
    let (method, target) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
    let fields = parse(target);
    let (status, title, text) = if method != "GET" || target.split('?').next() != Some(path) {
        ("404 Not Found", "Nothing here", "This address only waits for a login.")
    } else if field(&fields, "state") != Some(&state) {
        ("400 Bad Request", "Another login", "This page belongs to another login. Start again in the terminal.")
    } else if field(&fields, "error").is_some() {
        ("200 OK", "Not signed in", "The login was refused. The terminal says more.")
    } else {
        ("200 OK", "Signed in", "You can close this window and go back to the terminal.")
    };
    let page = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>{title} · KosmoKrator</title>\
         <style>:root{{color-scheme:light dark}}body{{font:16px/1.5 system-ui,sans-serif;display:grid;\
         place-content:center;min-height:90vh;text-align:center}}h1{{font-size:1.5rem}}</style>\
         <h1>{title}</h1><p>{text}</p></html>"
    );
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        page.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(page.as_bytes()).await?;
    stream.shutdown().await?;
    if status == "200 OK" {
        let _ = sender.try_send(fields);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn visit(address: &str) -> String {
        let (host, path) = address.strip_prefix("http://").unwrap().split_once('/').unwrap();
        let mut stream = TcpStream::connect(host).await.unwrap();
        stream.write_all(format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes()).await.unwrap();
        let mut page = String::new();
        stream.read_to_string(&mut page).await.unwrap();
        page
    }

    #[tokio::test]
    async fn only_the_own_answer_counts() {
        let callback = Callback::listen(&[0], "/callback").await.unwrap();
        let address = callback.address();
        let (host, _) = address.strip_prefix("http://").unwrap().split_once('/').unwrap();
        // A connection that never says anything.
        let _idle = TcpStream::connect(host).await.unwrap();
        let waiting = tokio::spawn(async move { callback.wait("mine").await });
        assert!(visit(&address.replace("/callback", "/favicon.ico")).await.starts_with("HTTP/1.1 404"));
        assert!(visit(&format!("{address}?code=1&state=other")).await.contains("another login"));
        assert!(visit(&format!("{address}?code=a%2Fb&state=mine&iss=x")).await.contains("Signed in"));
        let fields = waiting.await.unwrap().unwrap();
        assert_eq!((field(&fields, "code"), field(&fields, "iss")), (Some("a/b"), Some("x")));
    }

    #[tokio::test]
    async fn a_refusal_ends_the_wait() {
        let callback = Callback::listen(&[0], "/callback").await.unwrap();
        let address = callback.address();
        let waiting = tokio::spawn(async move { callback.wait("s").await });
        visit(&format!("{address}?error=access_denied&error_description=You%20said%20no&state=s")).await;
        let fields = waiting.await.unwrap().unwrap();
        assert!(code(&fields).unwrap_err().to_string().contains("You said no"));
    }

    #[test]
    fn addresses_can_be_pasted() {
        let pasted = |text: &str| Callback::pasted(text, "s");
        assert_eq!(code(&pasted(" http://127.0.0.1:1/x?code=c&state=s\n").unwrap()).unwrap(), "c");
        assert!(pasted("http://127.0.0.1:1/x?code=c&state=t").is_err());
        assert!(code(&pasted("http://127.0.0.1:1/x?state=s").unwrap()).is_err());
    }
}
