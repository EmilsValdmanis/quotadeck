use super::command::{CommandError, output_with_input};
use serde_json::Value;
use tokio::process::Command;

use super::ProviderError;

// Keep credentials, including any returned by other CLI tools, out of argv.
fn config_value(value: &str) -> Result<String, ProviderError> {
    if value.chars().any(char::is_control) {
        return Err(ProviderError::Unavailable("Invalid usage request"));
    }
    Ok(format!(
        "\"{}\"",
        value.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

pub(super) async fn request_json(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&Value>,
) -> Result<Value, ProviderError> {
    let mut config = format!("url = {}\n", config_value(url)?);
    for (name, value) in headers {
        let header = config_value(&format!("{name}: {value}"))?;
        config.push_str(&format!("header = {header}\n"));
    }
    if let Some(body) = body {
        config.push_str("header = \"Content-Type: application/json\"\n");
        config.push_str(&format!(
            "data-raw = {}\n",
            config_value(&body.to_string())?
        ));
    }
    let mut curl = Command::new("curl");
    curl.args([
        "--disable",
        "--silent",
        "--globoff",
        "--proto",
        "=https",
        "--max-time",
        "15",
        "--max-filesize",
        "1048576",
        "--request",
        method,
        "--write-out",
        "\n%{http_code}",
        "--config",
        "-",
    ]);
    let output = output_with_input(curl, config.as_bytes())
        .await
        .map_err(|error| match error {
            CommandError::NotFound => {
                ProviderError::Unavailable("Install curl to read provider usage")
            }
            _ => ProviderError::Offline,
        })?;
    if !output.status.success() {
        return Err(ProviderError::Offline);
    }
    decode_response(&output.stdout)
}

fn decode_response(output: &[u8]) -> Result<Value, ProviderError> {
    let invalid = ProviderError::Unavailable("The usage service returned an unexpected response");
    let mut parts = output.rsplitn(2, |&b| b == b'\n');
    let status = parts.next().unwrap_or_default();
    let body = parts.next().ok_or(invalid.clone())?;
    match status {
        [b'2', _, _] => serde_json::from_slice(body).map_err(|_| invalid),
        b"401" | b"403" => Err(ProviderError::SignIn(
            "Check your provider sign-in and subscription permissions",
        )),
        b"429" => Err(ProviderError::RateLimited),
        [b'5', _, _] => Err(ProviderError::Offline),
        _ => Err(invalid),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_http_status_separately_from_private_response_content() {
        assert_eq!(
            decode_response(b"{\"remaining\":0}\n200"),
            Ok(json!({"remaining":0}))
        );
        for status in ["401", "403", "429", "500", "302", "404", "200"] {
            let error =
                decode_response(format!("private response\n{status}").as_bytes()).unwrap_err();
            assert!(!error.to_string().contains("private"));
            if status == "429" {
                assert_eq!(error, ProviderError::RateLimited);
            }
        }
    }

    #[test]
    fn quotes_credentials_and_rejects_embedded_control_characters() {
        assert_eq!(config_value(r#"a"b\c"#).unwrap(), r#""a\"b\\c""#);
        assert!(config_value("a\r\nb").is_err());
    }
}
