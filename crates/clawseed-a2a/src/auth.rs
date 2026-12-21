//! Outbound A2A auth profile resolution.

use clawseed_config::schema::A2aAuthProfileConfig;

use crate::error::A2aError;

/// Resolve request headers for an auth profile, reading secrets from process
/// environment variables. Secrets are never logged or embedded in errors.
pub fn resolve_auth_headers(
    profile: &A2aAuthProfileConfig,
) -> Result<Vec<(String, String)>, A2aError> {
    resolve_auth_headers_with(profile, |name| std::env::var(name).ok())
}

/// Testable variant accepting an explicit secret lookup function.
pub fn resolve_auth_headers_with<F>(
    profile: &A2aAuthProfileConfig,
    lookup: F,
) -> Result<Vec<(String, String)>, A2aError>
where
    F: Fn(&str) -> Option<String>,
{
    let kind = profile.kind.trim().to_ascii_lowercase();
    let env_name = profile
        .token_env
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| A2aError::AuthMissing("auth profile has no token_env".into()))?;
    let token = lookup(env_name)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            A2aError::AuthMissing(format!("environment variable {env_name} is not set"))
        })?;
    match kind.as_str() {
        "bearer" => Ok(vec![(
            "Authorization".to_string(),
            format!("Bearer {token}"),
        )]),
        "api_key" => {
            let header = profile
                .header
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or("X-API-Key");
            Ok(vec![(header.to_string(), token)])
        }
        other => Err(A2aError::UnsupportedAuth(other.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bearer_and_api_key_headers_resolve_from_lookup() {
        let bearer = A2aAuthProfileConfig {
            kind: "bearer".into(),
            token_env: Some("TEST_TOKEN".into()),
            header: None,
        };
        let headers = resolve_auth_headers_with(&bearer, |name| {
            (name == "TEST_TOKEN").then(|| "secret-token".to_string())
        })
        .unwrap();
        assert_eq!(
            headers,
            vec![(
                "Authorization".to_string(),
                "Bearer secret-token".to_string()
            )]
        );

        let api = A2aAuthProfileConfig {
            kind: "api_key".into(),
            token_env: Some("TEST_KEY".into()),
            header: Some("X-Custom-Key".into()),
        };
        let headers = resolve_auth_headers_with(&api, |_| Some("k".into())).unwrap();
        assert_eq!(headers, vec![("X-Custom-Key".to_string(), "k".to_string())]);
    }

    #[test]
    fn missing_secret_and_unsupported_kind_are_typed_errors() {
        let missing = A2aAuthProfileConfig {
            kind: "bearer".into(),
            token_env: Some("MISSING_ENV_NAME".into()),
            header: None,
        };
        let err = resolve_auth_headers_with(&missing, |_| None).unwrap_err();
        assert_eq!(err.category(), "auth");
        assert!(!err.to_string().contains("secret"));

        let oauth = A2aAuthProfileConfig {
            kind: "oauth".into(),
            token_env: Some("TOKEN".into()),
            header: None,
        };
        let err = resolve_auth_headers_with(&oauth, |_| Some("x".into())).unwrap_err();
        assert_eq!(err.category(), "unsupported");
    }
}
