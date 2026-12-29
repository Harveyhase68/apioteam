//! Postman collections, format 2.0 and 2.1. A collection becomes a project and
//! every folder with requests a collection.

use super::{collection, missing_file, project, request};
use crate::domain::{
    ApiKeyPlacement, Auth, Body, Field, OAuth2Grant, Part, PartContent, RequestContent, SecretOrText,
    SortMode, TextSyntax, Variable,
};
use crate::http::{is_sensitive, split_url};
use crate::library::{Object, order};
use crate::repository::Bundle;
use crate::{Error, Result};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Things that ApiOTeam does not have, so that the user hears about them.
#[derive(Default)]
struct Lost {
    scripts: usize,
    examples: usize,
    auth: BTreeSet<String>,
    dynamic: BTreeSet<String>,
}

pub(crate) fn parse(bytes: &[u8], path: &str) -> Result<Bundle> {
    let invalid = |reason: &str| Error::InvalidFile { path: path.into(), reason: reason.into() };
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let unknown = "it is neither an ApiOTeam export nor a Postman collection";
    let root: Value = serde_json::from_slice(bytes).map_err(|_| invalid(unknown))?;
    // The API of Postman wraps collections.
    let root = root.get("collection").unwrap_or(&root);
    let schema = text(&root["info"]["schema"]);
    if !schema.contains("/v2.") || !root["item"].is_array() {
        let old = root.get("requests").is_some() && root.get("order").is_some();
        return Err(invalid(if old { "it is a Postman collection v1; export it as v2.1" } else { unknown }));
    }

    let mut bundle = Bundle { foreign: true, ..Bundle::default() };
    let mut lost = Lost::default();
    let mut project = project(&named(&root["info"]["name"], "Postman collection"));
    project.content.description = description(&root["info"]["description"]);
    project.content.settings.sort = SortMode::Manual;
    for variable in array(&root["variable"]) {
        let name = or_text(&variable["key"], &variable["id"]);
        if name.is_empty() || variable["disabled"] == true {
            continue;
        }
        if text(&variable["type"]) == "secret" || is_sensitive(&name) {
            bundle.secret_variables.insert((project.meta.id, name.clone()));
        }
        project
            .content
            .variables
            .push(Variable { name, value: SecretOrText::Text(scalar(&variable["value"])) });
    }
    lost.scripts += array(&root["event"]).len();

    let mut folders = Vec::new();
    flatten(root, &project.name, "", &root["auth"], &mut folders, &mut lost);
    let keys = order::spread(folders.len());
    let project_id = project.meta.id;
    bundle.objects.push(Object::Project(project));
    let mut requests = Vec::new();
    for (folder, key) in folders.into_iter().zip(keys) {
        let mut target = collection(project_id, &folder.name);
        target.sort_key = key;
        target.content.description = folder.description;
        target.content.settings.sort = SortMode::Manual;
        let keys = order::spread(folder.requests.len());
        for ((name, content), key) in folder.requests.into_iter().zip(keys) {
            let mut item = request(target.meta.id, &name, content);
            item.sort_key = key;
            requests.push(Object::Request(item));
        }
        bundle.objects.push(Object::Collection(target));
    }
    find_dynamic(root, &mut lost.dynamic);
    bundle.objects.extend(requests);
    let list = |items: BTreeSet<String>| items.into_iter().collect::<Vec<_>>().join(", ");
    if lost.scripts > 0 {
        bundle.notes.push(format!("{} scripts were not imported.", lost.scripts));
    }
    if lost.examples > 0 {
        bundle.notes.push(format!("{} example responses were not imported.", lost.examples));
    }
    if !lost.auth.is_empty() {
        bundle.notes.push(format!("Unsupported authentication: {}.", list(lost.auth)));
    }
    if !lost.dynamic.is_empty() {
        bundle.notes.push(format!("Dynamic variables have no value here: {}.", list(lost.dynamic)));
    }
    Ok(bundle)
}

struct Folder {
    name: String,
    description: String,
    requests: Vec<(String, RequestContent)>,
}

/// Turns nested folders into a list. Authentication is inherited in Postman,
/// so it is written into every request.
fn flatten(item: &Value, name: &str, path: &str, auth: &Value, folders: &mut Vec<Folder>, lost: &mut Lost) {
    let index = folders.len();
    folders.push(Folder {
        name: name.into(),
        description: description(&item["description"]),
        requests: vec![],
    });
    for child in array(&item["item"]) {
        lost.scripts += array(&child["event"]).len();
        lost.examples += array(&child["response"]).len();
        let own = if child["auth"].is_object() { &child["auth"] } else { auth };
        if child["item"].is_array() {
            let name = named(&child["name"], "Folder");
            let path = if path.is_empty() { name } else { format!("{path} / {name}") };
            flatten(child, &path, &path, own, folders, lost);
        } else if !child["request"].is_null() {
            let content = convert(&child["request"], own, lost);
            folders[index].requests.push((named(&child["name"], "Request"), content));
        }
    }
    if folders[index].requests.is_empty() && folders[index].description.is_empty() {
        folders.remove(index);
    }
}

fn convert(source: &Value, inherited: &Value, lost: &mut Lost) -> RequestContent {
    let mut content = RequestContent::default();
    if let Some(url) = source.as_str() {
        (content.url, content.query) = split_url(url);
        return content;
    }
    if let Some(method) = source["method"].as_str().filter(|method| !method.is_empty()) {
        content.method = method.into();
    }
    let url = &source["url"];
    let raw = url.as_str().or_else(|| url["raw"].as_str()).unwrap_or_default();
    (content.url, content.query) = split_url(raw);
    if url["query"].is_array() {
        content.query = fields(&url["query"]);
    }
    for variable in array(&url["variable"]) {
        let name = text(&variable["key"]);
        let value = scalar(&variable["value"]);
        let value = if value.is_empty() { format!("{{{{{name}}}}}") } else { value };
        let segments = content.url.split('/').map(|segment| match segment.strip_prefix(':') {
            Some(segment) if segment == name => value.as_str(),
            _ => segment,
        });
        content.url = segments.collect::<Vec<_>>().join("/");
    }
    content.headers = fields(&source["header"]);
    let auth = if source["auth"].is_object() { &source["auth"] } else { inherited };
    content.auth = convert_auth(auth, lost);
    content.body = convert_body(&source["body"], &mut content.headers);
    super::curl::basic_from_header(&mut content);
    content
}

fn convert_body(body: &Value, headers: &mut Vec<Field>) -> Body {
    let json_text = |text: &str| Body::Text { syntax: TextSyntax::Json, media_type: None, text: text.into() };
    if body["disabled"] == true {
        return Body::None;
    }
    match text(&body["mode"]) {
        "raw" => {
            let raw = text(&body["raw"]).replace("\r\n", "\n");
            if raw.is_empty() {
                return Body::None;
            }
            let syntax = match text(&body["options"]["raw"]["language"]) {
                "json" => TextSyntax::Json,
                "xml" => TextSyntax::Xml,
                "text" => TextSyntax::Text,
                "" if raw.trim_start().starts_with(['{', '[']) => TextSyntax::Json,
                _ => TextSyntax::Raw,
            };
            // Listed as a header there; here it is a property of the body.
            let is_type = |header: &Field| header.enabled && header.name.eq_ignore_ascii_case("content-type");
            let media_type = headers.iter().position(is_type).and_then(|index| headers.remove(index).value);
            Body::Text { syntax, media_type, text: raw.as_str().into() }
        }
        "urlencoded" => Body::FormUrlEncoded { fields: fields(&body["urlencoded"]) },
        "formdata" => Body::Multipart {
            parts: array(&body["formdata"])
                .iter()
                .flat_map(|part| {
                    let (name, enabled) = (text(&part["key"]).to_owned(), part["disabled"] != true);
                    let media_type = part["contentType"].as_str().map(Into::into);
                    let files: Vec<&str> = match &part["src"] {
                        Value::Array(files) => files.iter().filter_map(Value::as_str).collect(),
                        file => file.as_str().into_iter().collect(),
                    };
                    let contents: Vec<PartContent> = if text(&part["type"]) == "file" {
                        let files = if files.is_empty() { vec!["file"] } else { files };
                        let file = |path| PartContent::File { file: missing_file(path, media_type.clone()) };
                        files.into_iter().map(file).collect()
                    } else {
                        vec![PartContent::Text { value: scalar(&part["value"]) }]
                    };
                    contents.into_iter().map(move |content| Part { name: name.clone(), enabled, content })
                })
                .collect(),
        },
        "file" => {
            Body::Binary { file: missing_file(or_text(&body["file"]["src"], &json!("file")).as_str(), None) }
        }
        "graphql" => {
            let variables = text(&body["graphql"]["variables"]);
            let variables: Value = serde_json::from_str(variables).unwrap_or(json!({}));
            let value = json!({ "query": body["graphql"]["query"], "variables": variables });
            json_text(&serde_json::to_string_pretty(&value).unwrap_or_default())
        }
        _ => Body::None,
    }
}

fn convert_auth(auth: &Value, lost: &mut Lost) -> Auth {
    let kind = text(&auth["type"]);
    // A list of keys and values since 2.1, an object before.
    let get = |key: &str| match &auth[kind] {
        Value::Array(items) => items
            .iter()
            .find(|item| item["key"] == key)
            .map(|item| scalar(&item["value"]))
            .unwrap_or_default(),
        object => scalar(&object[key]),
    };
    let secret = |key: &str| SecretOrText::Text(get(key));
    match kind {
        "" | "noauth" => Auth::None,
        "basic" => Auth::Basic { username: get("username"), password: secret("password") },
        "bearer" => Auth::Bearer { token: secret("token") },
        "apikey" => Auth::ApiKey {
            name: get("key"),
            value: secret("value"),
            placement: if get("in") == "query" { ApiKeyPlacement::Query } else { ApiKeyPlacement::Header },
        },
        "jwt" => {
            let algorithm = get("algorithm");
            let key = if algorithm.starts_with("HS") { "secret" } else { "privateKey" };
            Auth::JwtBearer { key: secret(key), claims: get("payload"), algorithm }
        }
        "oauth1" => Auth::OAuth1 {
            signature_method: get("signatureMethod"),
            consumer_key: get("consumerKey"),
            consumer_secret: secret("consumerSecret"),
            token: get("token"),
            token_secret: secret("tokenSecret"),
        },
        "oauth2" => {
            let grant = match get("grant_type").as_str() {
                "client_credentials" => OAuth2Grant::ClientCredentials,
                "" if get("authUrl").is_empty() => {
                    return Auth::Bearer { token: secret("accessToken") };
                }
                "" | "authorization_code" | "authorization_code_with_pkce" => {
                    OAuth2Grant::AuthorizationCode { authorization_url: get("authUrl"), redirect_port: None }
                }
                other => {
                    lost.auth.insert(format!("OAuth 2.0 {other}"));
                    return Auth::None;
                }
            };
            Auth::OAuth2 {
                grant,
                token_url: get("accessTokenUrl"),
                client_id: get("clientId"),
                client_secret: Some(get("clientSecret"))
                    .filter(|text| !text.is_empty())
                    .map(SecretOrText::Text),
                scopes: get("scope").split_whitespace().map(Into::into).collect(),
            }
        }
        other => {
            lost.auth.insert(other.into());
            Auth::None
        }
    }
}

fn fields(value: &Value) -> Vec<Field> {
    let field = |item: &Value| Field {
        name: text(&item["key"]).into(),
        value: (!item["value"].is_null()).then(|| scalar(&item["value"])),
        enabled: item["disabled"] != true,
        description: description(&item["description"]),
    };
    array(value).iter().filter(|item| item.is_object()).map(field).collect()
}

/// `{{$guid}}` and the like.
fn find_dynamic(value: &Value, found: &mut BTreeSet<String>) {
    match value {
        Value::String(text) => {
            for part in text.split("{{$").skip(1) {
                if let Some((name, _)) = part.split_once("}}") {
                    found.insert(format!("${name}"));
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| find_dynamic(item, found)),
        Value::Object(fields) => {
            for (name, value) in fields {
                if name != "event" && name != "response" {
                    find_dynamic(value, found);
                }
            }
        }
        _ => {}
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn or_text(value: &Value, other: &Value) -> String {
    value.as_str().filter(|text| !text.is_empty()).unwrap_or(text(other)).to_owned()
}

fn named(value: &Value, default: &str) -> String {
    let name = text(value).trim();
    if name.is_empty() { default.into() } else { name.into() }
}

/// Numbers and truth values are allowed almost everywhere.
fn scalar(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn description(value: &Value) -> String {
    or_text(value, &value["content"])
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_authentication_and_bodies_are_converted() {
        let source = json!({
            "info": { "name": "Shop", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json" },
            "auth": { "type": "bearer", "bearer": [{ "key": "token", "value": "inherited" }] },
            "variable": [{ "key": "base", "value": "https://x.test" }, { "key": "api_key", "value": 5 }],
            "event": [{ "listen": "test" }],
            "item": [
                { "name": "Top", "request": "https://x.test/a?b=1" },
                { "name": "Orders", "item": [
                    { "name": "Old", "item": [
                        { "name": "Get", "response": [{}], "request": {
                            "method": "GET", "auth": { "type": "noauth" },
                            "url": { "raw": "{{base}}/:id/x?q", "query": [{ "key": "q", "value": null, "disabled": true }],
                                     "variable": [{ "key": "id", "value": "7" }] } } }
                    ] },
                    { "name": "Create", "request": {
                        "method": "POST", "url": { "raw": "{{base}}/orders" },
                        "header": [{ "key": "Content-Type", "value": "application/json" }],
                        "body": { "mode": "raw", "raw": "{\"id\": \"{{$guid}}\"}" } } }
                ] }
            ]
        });
        let bundle = parse(source.to_string().as_bytes(), "x").unwrap();
        let names: Vec<_> = bundle.objects.iter().map(Object::name).collect();
        assert_eq!(names, ["Shop", "Shop", "Orders", "Orders / Old", "Top", "Create", "Get"]);
        let requests: Vec<_> = bundle
            .objects
            .iter()
            .filter_map(|object| match object {
                Object::Request(request) => Some(&request.content),
                _ => None,
            })
            .collect();
        assert_eq!(requests[1].auth, Auth::Bearer { token: SecretOrText::Text("inherited".into()) });
        assert!(requests[1].headers.is_empty());
        assert_eq!((requests[2].url.as_str(), &requests[2].auth), ("{{base}}/7/x", &Auth::None));
        assert_eq!((requests[2].query[0].enabled, &requests[2].query[0].value), (false, &None));
        assert_eq!(bundle.secret_variables.len(), 1);
        assert_eq!(bundle.notes.len(), 3);
    }

    #[test]
    fn other_files_are_refused() {
        for text in ["", "{}", "[1]", r#"{"requests":[],"order":[]}"#, r#"{"info":{"schema":"/v2.1"}}"#] {
            assert!(matches!(parse(text.as_bytes(), "x"), Err(Error::InvalidFile { .. })), "{text}");
        }
    }
}
