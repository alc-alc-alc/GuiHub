use reqwest::{header::ACCEPT, Client, StatusCode};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
    time::Duration,
};
use thiserror::Error;

const SERVICE_NAME: &str = "guihub";
const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
const DEVICE_TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
const USER_API_URL: &str = "https://api.github.com/user";
const USER_AGENT: &str = "GuiHub/0.1";

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("a GitHub OAuth client ID is required")]
    ClientIdMissing,
    #[error("GitHub rejected the OAuth client ID")]
    InvalidClientId,
    #[error("Device Flow is not enabled for this GitHub OAuth App")]
    DeviceFlowDisabled,
    #[error("GitHub rejected the credential")]
    InvalidCredential,
    #[error("GitHub authorization was denied")]
    Denied,
    #[error("GitHub device authorization expired")]
    Expired,
    #[error("GitHub authorization is still pending")]
    Pending,
    #[error("GitHub temporarily asked the client to slow down")]
    SlowDown,
    #[error("GitHub request failed")]
    Network,
    #[error("could not reach github.com to request a device code")]
    DeviceCodeNetwork,
    #[error("could not reach github.com to exchange the device code")]
    DeviceTokenNetwork,
    #[error("could not reach api.github.com to validate the account")]
    UserApiNetwork,
    #[error("GitHub returned an unexpected response")]
    Response,
    #[error("could not access token storage: {0}")]
    Storage(#[from] std::io::Error),
}

#[derive(Clone)]
pub struct AuthService {
    client: Client,
    data_dir: PathBuf,
}

pub struct DeviceFlow {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

pub enum DevicePoll {
    Pending,
    SlowDown,
    AccessToken(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenStorage {
    Keyring,
    FileFallback,
}

#[derive(Serialize, Deserialize, Default)]
struct TokenFile {
    #[serde(default)]
    accounts: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct DeviceCodeResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: Option<u64>,
}

#[derive(Deserialize)]
struct AccessTokenResponse {
    access_token: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct OAuthErrorResponse {
    error: Option<String>,
}

#[derive(Deserialize)]
struct GithubUser {
    login: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiRateLimit {
    pub remaining: u64,
    pub limit: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiStatus {
    pub online: bool,
    pub rate_limit: Option<ApiRateLimit>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct GithubRepository {
    pub full_name: String,
    pub private: bool,
    pub description: Option<String>,
}

#[derive(Deserialize)]
struct RateLimitResponse {
    rate: RateLimitResource,
}

#[derive(Deserialize)]
struct RateLimitResource {
    remaining: u64,
    limit: u64,
}

impl AuthService {
    pub fn new(data_dir: impl Into<PathBuf>) -> Result<Self, AuthError> {
        let client = Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| AuthError::Network)?;
        Ok(Self {
            client,
            data_dir: data_dir.into(),
        })
    }

    pub async fn start_device_flow(&self, client_id: &str) -> Result<DeviceFlow, AuthError> {
        if client_id.trim().is_empty() {
            return Err(AuthError::ClientIdMissing);
        }
        let response = self
            .client
            .post(DEVICE_CODE_URL)
            .header(ACCEPT, "application/json")
            .form(&[("client_id", client_id), ("scope", "repo read:org")])
            .send()
            .await
            .map_err(|_| AuthError::DeviceCodeNetwork)?;
        if !response.status().is_success() {
            let error = response
                .json::<OAuthErrorResponse>()
                .await
                .ok()
                .and_then(|body| body.error);
            return Err(map_oauth_error(error.as_deref()));
        }
        let code: DeviceCodeResponse = response.json().await.map_err(|_| AuthError::Response)?;
        Ok(DeviceFlow {
            device_code: code.device_code,
            user_code: code.user_code,
            verification_uri: code.verification_uri,
            expires_in: code.expires_in,
            interval: code.interval.unwrap_or(5).max(1),
        })
    }

    pub async fn poll_device_flow(
        &self,
        client_id: &str,
        device_code: &str,
    ) -> Result<DevicePoll, AuthError> {
        let response = self
            .client
            .post(DEVICE_TOKEN_URL)
            .header(ACCEPT, "application/json")
            .form(&[
                ("client_id", client_id),
                ("device_code", device_code),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ])
            .send()
            .await
            .map_err(|_| AuthError::DeviceTokenNetwork)?;
        let status = response.status();
        if !status.is_success() && status != StatusCode::BAD_REQUEST {
            let error = response
                .json::<OAuthErrorResponse>()
                .await
                .ok()
                .and_then(|body| body.error);
            return Err(map_oauth_error(error.as_deref()));
        }
        let body: AccessTokenResponse = response.json().await.map_err(|_| AuthError::Response)?;
        if let Some(token) = body.access_token.filter(|token| !token.is_empty()) {
            return Ok(DevicePoll::AccessToken(token));
        }
        match body.error.as_deref() {
            Some("authorization_pending") => Ok(DevicePoll::Pending),
            Some("slow_down") => Ok(DevicePoll::SlowDown),
            Some("expired_token") => Err(AuthError::Expired),
            Some("access_denied") => Err(AuthError::Denied),
            error => Err(map_oauth_error(error)),
        }
    }

    /// Queries GitHub's live rate-limit endpoint; a stored account token is used when available.
    /// Authentication material is only attached to the HTTPS request and is never returned or logged.
    pub async fn api_status(&self, login: Option<&str>) -> ApiStatus {
        let mut request = self
            .client
            .get("https://api.github.com/rate_limit")
            .header(ACCEPT, "application/vnd.github+json");
        if let Some(token) = login.and_then(|login| self.load_token(login).ok().flatten()) {
            request = request.bearer_auth(token);
        }
        let Ok(response) = request.send().await else {
            return ApiStatus {
                online: false,
                rate_limit: None,
            };
        };
        if !response.status().is_success() {
            return ApiStatus {
                online: false,
                rate_limit: None,
            };
        }
        let rate_limit = response
            .json::<RateLimitResponse>()
            .await
            .ok()
            .map(|result| ApiRateLimit {
                remaining: result.rate.remaining,
                limit: result.rate.limit,
            });
        ApiStatus {
            online: true,
            rate_limit,
        }
    }

    /// Returns every repository visible to the signed-in account, newest updates first.
    pub async fn list_user_repositories(
        &self,
        login: &str,
    ) -> Result<Vec<GithubRepository>, AuthError> {
        let token = self
            .load_token(login)?
            .ok_or(AuthError::InvalidCredential)?;
        let mut repositories = Vec::new();
        let mut page: u32 = 1;
        loop {
            let page_string = page.to_string();
            let response = self
                .client
                .get("https://api.github.com/user/repos")
                .header(ACCEPT, "application/vnd.github+json")
                .bearer_auth(&token)
                .query(&[
                    ("visibility", "all"),
                    ("affiliation", "owner,collaborator,organization_member"),
                    ("per_page", "100"),
                    ("sort", "updated"),
                    ("page", page_string.as_str()),
                ])
                .send()
                .await
                .map_err(|_| AuthError::UserApiNetwork)?;
            if response.status() == StatusCode::UNAUTHORIZED {
                return Err(AuthError::InvalidCredential);
            }
            if !response.status().is_success() {
                return Err(AuthError::Response);
            }
            let page_repositories = response
                .json::<Vec<GithubRepository>>()
                .await
                .map_err(|_| AuthError::Response)?;
            let has_more = page_repositories.len() == 100;
            repositories.extend(page_repositories);
            if !has_more {
                break;
            }
            let Some(next_page) = page.checked_add(1) else {
                break;
            };
            page = next_page;
        }
        Ok(repositories)
    }

    pub async fn validate_token(&self, token: &str) -> Result<String, AuthError> {
        let response = self
            .client
            .get(USER_API_URL)
            .header(ACCEPT, "application/vnd.github+json")
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| AuthError::UserApiNetwork)?;
        if response.status() == StatusCode::UNAUTHORIZED {
            return Err(AuthError::InvalidCredential);
        }
        if !response.status().is_success() {
            return Err(AuthError::Response);
        }
        let user: GithubUser = response.json().await.map_err(|_| AuthError::Response)?;
        Ok(user.login)
    }

    /// Returns the backend used. Tokens never enter logs or configuration.
    pub fn store_token(&self, login: &str, token: &str) -> Result<TokenStorage, AuthError> {
        if let Ok(entry) = keyring::Entry::new(SERVICE_NAME, login) {
            if entry.set_password(token).is_ok() {
                let _ = self.remove_fallback_account(login);
                return Ok(TokenStorage::Keyring);
            }
        }
        let mut file = self.read_token_file()?;
        file.accounts.insert(login.to_owned(), token.to_owned());
        self.write_token_file(&file)?;
        Ok(TokenStorage::FileFallback)
    }

    pub fn load_token(&self, login: &str) -> Result<Option<String>, AuthError> {
        if let Ok(entry) = keyring::Entry::new(SERVICE_NAME, login) {
            if let Ok(token) = entry.get_password() {
                return Ok(Some(token));
            }
        }
        Ok(self.read_token_file()?.accounts.remove(login))
    }

    pub fn delete_token(&self, login: &str) -> Result<(), AuthError> {
        if let Ok(entry) = keyring::Entry::new(SERVICE_NAME, login) {
            let _ = entry.delete_credential();
        }
        self.remove_fallback_account(login)
    }

    fn token_file(&self) -> PathBuf {
        self.data_dir.join("tokens.toml")
    }

    fn read_token_file(&self) -> Result<TokenFile, AuthError> {
        let path = self.token_file();
        match fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|_| AuthError::Response),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(TokenFile::default()),
            Err(error) => Err(error.into()),
        }
    }

    fn write_token_file(&self, tokens: &TokenFile) -> Result<(), AuthError> {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        fs::create_dir_all(&self.data_dir)?;
        let path = self.token_file();
        let temporary = self.data_dir.join("tokens.toml.tmp");
        let contents = toml::to_string(tokens).map_err(|_| AuthError::Response)?;
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))?;
        fs::rename(&temporary, &path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        Ok(())
    }

    fn remove_fallback_account(&self, login: &str) -> Result<(), AuthError> {
        let path = self.token_file();
        if !path.exists() {
            return Ok(());
        }
        let mut file = self.read_token_file()?;
        file.accounts.remove(login);
        if file.accounts.is_empty() {
            fs::remove_file(path)?;
        } else {
            self.write_token_file(&file)?;
        }
        Ok(())
    }
}

fn map_oauth_error(error: Option<&str>) -> AuthError {
    match error {
        Some("incorrect_client_credentials") | Some("invalid_client") => AuthError::InvalidClientId,
        Some("device_flow_disabled") | Some("unsupported_grant_type") => {
            AuthError::DeviceFlowDisabled
        }
        _ => AuthError::Response,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_user_repository_response() {
        let repository: GithubRepository = serde_json::from_str(
            r#"{"full_name":"octocat/Hello-World","private":false,"description":"A sample repository","html_url":"https://github.com/octocat/Hello-World"}"#,
        )
        .unwrap();
        assert_eq!(repository.full_name, "octocat/Hello-World");
        assert!(!repository.private);
        assert_eq!(
            repository.description.as_deref(),
            Some("A sample repository")
        );
    }

    #[test]
    fn parses_github_rate_limit_response() {
        let response: RateLimitResponse = serde_json::from_str(
            r#"{"resources":{"core":{"limit":5000,"remaining":4321,"reset":1700000000}},"rate":{"limit":60,"remaining":42,"reset":1700000000}}"#,
        )
        .unwrap();
        assert_eq!(response.rate.limit, 60);
        assert_eq!(response.rate.remaining, 42);
    }

    #[test]
    fn oauth_configuration_errors_are_actionable() {
        assert!(matches!(
            map_oauth_error(Some("incorrect_client_credentials")),
            AuthError::InvalidClientId
        ));
        assert!(matches!(
            map_oauth_error(Some("device_flow_disabled")),
            AuthError::DeviceFlowDisabled
        ));
    }

    #[test]
    fn fallback_token_file_is_private_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let auth = AuthService::new(dir.path()).unwrap();
        let mut tokens = TokenFile::default();
        tokens
            .accounts
            .insert("sample-user".into(), "fake-test-token".into());
        auth.write_token_file(&tokens).unwrap();
        assert_eq!(
            auth.read_token_file()
                .unwrap()
                .accounts
                .get("sample-user")
                .map(String::as_str),
            Some("fake-test-token")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.path().join("tokens.toml"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        auth.remove_fallback_account("sample-user").unwrap();
        assert!(!dir.path().join("tokens.toml").exists());
    }
}
