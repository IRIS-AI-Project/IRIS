use reqwest::{
    Client, Url,
    multipart::{Form, Part},
    redirect::Policy,
};
use serde_json::Value;
use std::time::Duration;

/// Constructed without network access. The key is never included in errors or metadata.
#[derive(Clone)]
pub struct DeepSeekFiles {
    client: std::sync::Arc<std::sync::OnceLock<Result<Client, String>>>,
    endpoint: Url,
    key: Option<String>,
}

impl DeepSeekFiles {
    pub fn new(base_url: &str, key: Option<String>) -> Result<Self, String> {
        let base = base_url.trim_end_matches('/').trim_end_matches("/v1");
        let endpoint = Url::parse(&format!("{base}/files"))
            .map_err(|_| "Некорректный адрес DeepSeek.".to_owned())?;
        if !matches!(endpoint.scheme(), "http" | "https")
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err("Некорректный адрес DeepSeek.".into());
        }
        let client = std::sync::Arc::new(std::sync::OnceLock::new());
        Ok(Self {
            client,
            endpoint,
            key,
        })
    }

    fn client(&self) -> Result<&Client, String> {
        self.client
            .get_or_init(|| {
                Client::builder()
                    .redirect(Policy::none())
                    .timeout(Duration::from_secs(660))
                    .build()
                    .map_err(|_| "Не удалось создать клиент DeepSeek.".to_owned())
            })
            .as_ref()
            .map_err(Clone::clone)
    }
    fn key(&self) -> Result<&str, String> {
        self.key
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "Для обработки файлов настройте API-ключ DeepSeek.".into())
    }

    pub async fn upload(&self, name: &str, data: &[u8], purpose: &str) -> Result<String, String> {
        let key = self.key()?;
        let part = Part::bytes(data.to_vec())
            .file_name(name.to_owned())
            .mime_str("application/octet-stream")
            .map_err(|_| "Некорректный файл.".to_owned())?;
        let form = Form::new()
            .text("purpose", purpose.to_owned())
            .text("expires_after[anchor]", "created_at")
            .text("expires_after[seconds]", "7200")
            .part("file", part);
        let response = self
            .client()?
            .post(self.endpoint.clone())
            .bearer_auth(key)
            .multipart(form)
            .send()
            .await
            .map_err(|_| {
                "Не удалось получить обработанный файл от DeepSeek. Повторите загрузку.".to_owned()
            })?;
        if !response.status().is_success() {
            return Err(match response.status().as_u16() {
                400 => "DeepSeek не смог прочитать файл. Проверьте формат и защиту паролем.",
                401 => "Проверьте API-ключ DeepSeek.",
                402 => "Недостаточно средств на счёте DeepSeek.",
                413 => "Файл слишком большой для DeepSeek.",
                429 => "DeepSeek занят обработкой файлов. Повторите позже.",
                504 => "DeepSeek не успел разобрать файл. Выберите меньшую часть.",
                _ => "Не удалось обработать файл в DeepSeek. Повторите позже.",
            }
            .into());
        }
        let value: Value = response
            .json()
            .await
            .map_err(|_| "Некорректный ответ DeepSeek.".to_owned())?;
        value["id"]
            .as_str()
            .filter(|id| valid_id(id))
            .map(str::to_owned)
            .ok_or_else(|| "DeepSeek не вернул идентификатор обработанного файла.".into())
    }

    pub async fn delete(&self, id: &str) -> Result<(), String> {
        if !valid_id(id) {
            return Err("Некорректный идентификатор файла.".into());
        }
        let mut endpoint = self.endpoint.clone();
        endpoint
            .path_segments_mut()
            .map_err(|_| "Некорректный адрес DeepSeek.".to_owned())?
            .push(id);
        let response = self
            .client()?
            .delete(endpoint)
            .bearer_auth(self.key()?)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|_| "Не удалось удалить облачный файл.".to_owned())?;
        if response.status().is_success() || response.status().as_u16() == 404 {
            Ok(())
        } else {
            Err("Не удалось удалить облачный файл.".into())
        }
    }
}

fn valid_id(id: &str) -> bool {
    id.starts_with("file-")
        && id.len() > 5
        && id.len() <= 200
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}
