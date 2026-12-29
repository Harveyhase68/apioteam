//! Adds the chosen authentication to a request.

use super::prepare::{Prepared, add_header};
use crate::domain::{ApiKeyPlacement, Auth, SecretOrText};
use crate::{Error, Result};
use aws_lc_rs::{hmac, rand};
use base64::prelude::{BASE64_STANDARD, Engine};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use reqwest::Url;
use reqwest::header::HeaderName;

pub const JWT_ALGORITHMS: [&str; 12] = [
    "HS256", "HS384", "HS512", "RS256", "RS384", "RS512", "PS256", "PS384", "PS512", "ES256", "ES384",
    "EdDSA",
];

/// `auth` is resolved. `token` is the access token of OAuth 2.0.
/// A header the user wrote is never replaced.
pub fn authorize(request: &mut Prepared, auth: &Auth, token: Option<&str>) -> Result<()> {
    let value = match auth {
        Auth::None => return Ok(()),
        Auth::ApiKey { name, value, placement } => {
            if name.trim().is_empty() {
                return Err(Error::InvalidRequest("Enter the name of the API key.".into()));
            }
            match placement {
                ApiKeyPlacement::Header => return credential(request, name, plain(value)),
                ApiKeyPlacement::Query => {
                    request.url.query_pairs_mut().append_pair(name.trim(), plain(value));
                    return Ok(());
                }
            }
        }
        Auth::Basic { username, password } => {
            if username.contains(':') {
                return Err(Error::InvalidRequest("A user name for Basic must not contain “:”.".into()));
            }
            let pair = format!("{username}:{}", plain(password));
            format!("Basic {}", BASE64_STANDARD.encode(pair))
        }
        Auth::Bearer { token } => bearer(plain(token))?,
        Auth::JwtBearer { algorithm, claims, key } => bearer(&jwt(algorithm, claims, plain(key))?)?,
        Auth::OAuth1 { signature_method, consumer_key, consumer_secret, token, token_secret } => {
            let mut random = [0; 16];
            rand::fill(&mut random).map_err(|_| Error::Panicked)?;
            OAuth1 {
                method: signature_method,
                consumer: (consumer_key, plain(consumer_secret)),
                token: (token, plain(token_secret)),
                nonce: &random.iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
                timestamp: crate::domain::now().unix_timestamp(),
            }
            .header(request)?
        }
        Auth::OAuth2 { .. } => bearer(token.unwrap_or_default())?,
    };
    credential(request, "Authorization", &value)
}

/// Which header an authentication adds, if any.
pub fn header_name(auth: &Auth) -> Option<&str> {
    match auth {
        Auth::None | Auth::ApiKey { placement: ApiKeyPlacement::Query, .. } => None,
        Auth::ApiKey { name, .. } => Some(name.trim()),
        _ => Some("Authorization"),
    }
}

/// Adds a header that is only meant for the first server.
fn credential(request: &mut Prepared, name: &str, value: &str) -> Result<()> {
    if let Ok(name) = HeaderName::from_bytes(name.trim().as_bytes()) {
        if request.headers.contains_key(&name) {
            return Ok(());
        }
        request.credentials.push(name);
    }
    add_header(&mut request.headers, name, value)
}

fn plain(value: &SecretOrText) -> &str {
    match value {
        SecretOrText::Text(text) => text,
        // Resolving replaced all of them.
        SecretOrText::Secret { .. } => "",
    }
}

fn bearer(token: &str) -> Result<String> {
    match token.trim() {
        "" => Err(Error::InvalidRequest("Enter a token.".into())),
        token => Ok(format!("Bearer {token}")),
    }
}

fn jwt(algorithm: &str, claims: &str, key: &str) -> Result<String> {
    let invalid = |text: String| Error::InvalidRequest(text);
    let algorithm: Algorithm =
        algorithm.parse().map_err(|_| invalid(format!("“{algorithm}” is not a supported algorithm.")))?;
    let claims: serde_json::Map<String, serde_json::Value> = serde_json::from_str(claims)
        .map_err(|error| invalid(format!("The claims are not a JSON object: {error}.")))?;
    if key.is_empty() {
        return Err(invalid("Enter the signing key.".into()));
    }
    let pem = key.as_bytes();
    let encoding = match algorithm {
        Algorithm::HS256 | Algorithm::HS384 | Algorithm::HS512 => EncodingKey::from_secret(pem),
        Algorithm::ES256 | Algorithm::ES384 => EncodingKey::from_ec_pem(pem),
        Algorithm::EdDSA => EncodingKey::from_ed_pem(pem),
        _ => EncodingKey::from_rsa_pem(pem),
    };
    encoding.and_then(|key| jsonwebtoken::encode(&Header::new(algorithm), &claims, &key)).map_err(|_| {
        invalid("The signing key does not fit the algorithm. Private keys must be in PEM format.".into())
    })
}

/// OAuth 1.0a, RFC 5849.
struct OAuth1<'a> {
    method: &'a str,
    consumer: (&'a str, &'a str),
    token: (&'a str, &'a str),
    nonce: &'a str,
    timestamp: i64,
}

impl OAuth1<'_> {
    fn header(&self, request: &Prepared) -> Result<String> {
        let timestamp = self.timestamp.to_string();
        let mut own = vec![
            ("oauth_consumer_key", self.consumer.0),
            ("oauth_signature_method", self.method),
            ("oauth_timestamp", &timestamp),
            ("oauth_nonce", self.nonce),
            ("oauth_version", "1.0"),
        ];
        if !self.token.0.is_empty() {
            own.push(("oauth_token", self.token.0));
        }
        let base = base_string(request, &own);
        let key = format!("{}&{}", encode(self.consumer.1), encode(self.token.1));
        let signature = match self.method {
            "HMAC-SHA1" => sign(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &key, &base),
            "HMAC-SHA256" => sign(hmac::HMAC_SHA256, &key, &base),
            "PLAINTEXT" => key,
            other => {
                return Err(Error::InvalidRequest(format!("“{other}” is not a supported signature method.")));
            }
        };
        own.push(("oauth_signature", &signature));
        let parts: Vec<_> = own.iter().map(|(name, value)| format!("{name}=\"{}\"", encode(value))).collect();
        Ok(format!("OAuth {}", parts.join(", ")))
    }
}

fn sign(algorithm: hmac::Algorithm, key: &str, text: &str) -> String {
    BASE64_STANDARD.encode(hmac::sign(&hmac::Key::new(algorithm, key.as_bytes()), text.as_bytes()))
}

fn base_string(request: &Prepared, own: &[(&str, &str)]) -> String {
    let pairs = |text: &[u8]| -> Vec<(String, String)> {
        reqwest::Url::parse("form:")
            .map(|mut url| {
                url.set_query(std::str::from_utf8(text).ok());
                url.query_pairs().map(|(name, value)| (name.into_owned(), value.into_owned())).collect()
            })
            .unwrap_or_default()
    };
    let mut parameters = pairs(request.url.query().unwrap_or_default().as_bytes());
    let is_form = request.headers.get("content-type").is_some_and(|value| {
        value.as_bytes().to_ascii_lowercase().starts_with(b"application/x-www-form-urlencoded")
    });
    if let Some(body) = request.body.as_ref().filter(|_| is_form).and_then(|body| body.bytes()) {
        parameters.extend(pairs(body));
    }
    parameters.extend(own.iter().map(|(name, value)| (name.to_string(), value.to_string())));
    let mut encoded: Vec<_> = parameters.iter().map(|(a, b)| (encode(a), encode(b))).collect();
    encoded.sort();
    let parameters: Vec<_> = encoded.iter().map(|(name, value)| format!("{name}={value}")).collect();
    let mut address: Url = request.url.clone();
    address.set_query(None);
    address.set_fragment(None);
    let _ = address.set_username("");
    let _ = address.set_password(None);
    [request.method.as_str(), address.as_str(), &parameters.join("&")].map(encode).join("&")
}

/// Percent encoding as RFC 5849 defines it: everything but unreserved characters.
fn encode(text: &str) -> String {
    let encode = |byte: u8| match byte {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => char::from(byte).to_string(),
        _ => format!("%{byte:02X}"),
    };
    text.bytes().map(encode).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::RequestContent;
    use crate::http::payload::{Files, Payload};
    use crate::http::prepare::prepare;
    use jsonwebtoken::{DecodingKey, Validation};

    fn request(url: &str) -> Prepared {
        prepare(&RequestContent { url: url.into(), ..Default::default() }, &Files::new()).unwrap()
    }
    fn text(text: &str) -> SecretOrText {
        SecretOrText::Text(text.into())
    }
    fn authorization(auth: &Auth) -> Result<String> {
        let mut request = request("https://x.test");
        authorize(&mut request, auth, None)?;
        Ok(request.headers["authorization"].to_str().unwrap().into())
    }

    /// The example in RFC 5849, section 1.2.
    #[test]
    fn oauth1_matches_the_specification() {
        let request = request("http://photos.example.net/photos?file=vacation.jpg&size=original");
        let own = [
            ("oauth_consumer_key", "dpf43f3p2l4k3l03"),
            ("oauth_token", "nnch734d00sl2jdk"),
            ("oauth_signature_method", "HMAC-SHA1"),
            ("oauth_timestamp", "137131202"),
            ("oauth_nonce", "chapoH"),
        ];
        let signature = sign(
            hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
            "kd94hf93k423kf44&pfkkdhi9sl3r4s00",
            &base_string(&request, &own),
        );
        assert_eq!(signature, "MdpQcU8iPSUjWoN/UDMsK2sui9I=");
    }

    /// The example in RFC 5849, section 3.4.1.
    #[test]
    fn oauth1_normalizes_parameters() {
        let mut request = request("http://EXAMPLE.COM:80/request?b5=%3D%253D&a3=a&c%40=&a2=r%20b");
        request.method = reqwest::Method::POST;
        request.headers.insert("content-type", "application/x-www-form-urlencoded".parse().unwrap());
        let body = crate::domain::Body::Text {
            syntax: crate::domain::TextSyntax::Raw,
            media_type: None,
            text: crate::domain::TextLines(vec!["c2&a3=2+q".into()]),
        };
        request.body = Payload::new(&body, &Files::new()).unwrap().map(|(payload, _)| payload);
        let own = [
            ("oauth_consumer_key", "9djdj82h48djs9d2"),
            ("oauth_token", "kkk9d7dh3k39sjv7"),
            ("oauth_signature_method", "HMAC-SHA1"),
            ("oauth_timestamp", "137131201"),
            ("oauth_nonce", "7d8f3e4a"),
        ];
        assert_eq!(
            base_string(&request, &own),
            "POST&http%3A%2F%2Fexample.com%2Frequest&a2%3Dr%2520b%26a3%3D2%2520q%26a3%3Da%26b5%3D%253D%25253D\
             %26c%2540%3D%26c2%3D%26oauth_consumer_key%3D9djdj82h48djs9d2%26oauth_nonce%3D7d8f3e4a\
             %26oauth_signature_method%3DHMAC-SHA1%26oauth_timestamp%3D137131201%26oauth_token%3Dkkk9d7dh3k39sjv7"
        );
    }

    #[test]
    fn simple_types() {
        let basic = Auth::Basic { username: "Aladdin".into(), password: text("open sesame") };
        assert_eq!(authorization(&basic).unwrap(), "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==");
        assert_eq!(authorization(&Auth::Bearer { token: text(" abc ") }).unwrap(), "Bearer abc");
        assert!(authorization(&Auth::Bearer { token: text("") }).is_err());
        let mut request = request("https://x.test/?a=1");
        let placement = ApiKeyPlacement::Query;
        let key = Auth::ApiKey { name: "key".into(), value: text("a&b c"), placement };
        authorize(&mut request, &key, None).unwrap();
        assert_eq!(request.url.as_str(), "https://x.test/?a=1&key=a%26b+c");
    }

    #[test]
    fn own_headers_are_kept() {
        let mut request = request("https://x.test");
        request.headers.insert("authorization", "mine".parse().unwrap());
        authorize(&mut request, &Auth::Bearer { token: text("other") }, None).unwrap();
        assert_eq!(request.headers["authorization"], "mine");
    }

    #[test]
    fn json_web_tokens_can_be_verified() {
        let auth = |key: &str| Auth::JwtBearer {
            algorithm: "HS256".into(),
            claims: r#"{"sub":"me"}"#.into(),
            key: text(key),
        };
        let header = authorization(&auth("k")).unwrap();
        let mut rules = Validation::new(Algorithm::HS256);
        rules.required_spec_claims.clear();
        let token = header.strip_prefix("Bearer ").unwrap();
        let decoded = jsonwebtoken::decode::<serde_json::Value>(
            token,
            &DecodingKey::from_secret(b"k").unwrap(),
            &rules,
        )
        .unwrap();
        assert_eq!(decoded.claims["sub"], "me");
        assert!(authorization(&auth("")).is_err());
        for algorithm in JWT_ALGORITHMS {
            assert!(algorithm.parse::<Algorithm>().is_ok(), "{algorithm}");
        }
        assert!(jwt("RS256", "{}", "not a key").unwrap_err().to_string().contains("PEM"));
        assert!(jwt("HS256", "[]", "k").unwrap_err().to_string().contains("JSON object"));
    }
}
