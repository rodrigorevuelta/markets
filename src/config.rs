//! Configuración leída de variables de entorno (y del archivo `.env`).

use crate::model::Feed;

pub const DEFAULT_BASE_URL: &str = "https://data.alpaca.markets";
/// API de negociación: se usa solo para descargar la lista de activos del buscador.
pub const DEFAULT_TRADING_BASE_URL: &str = "https://paper-api.alpaca.markets";
/// Servidor WebSocket de datos en vivo (sin el feed al final).
pub const DEFAULT_STREAM_URL: &str = "wss://stream.data.alpaca.markets/v2";
pub const DEFAULT_ADJUSTMENT: &str = "split";
const ADJUSTMENT_VALUES: [&str; 4] = ["raw", "split", "dividend", "all"];

/// La variable se llama igual que en la documentación de Alpaca; se aceptan ambas.
const KEY_ID_VARS: [&str; 2] = ["ALPACA_API_KEY_ID", "APCA_API_KEY_ID"];
const SECRET_KEY_VARS: [&str; 2] = ["ALPACA_API_SECRET_KEY", "APCA_API_SECRET_KEY"];

#[derive(Debug, Clone)]
pub struct Config {
    pub api_key_id: String,
    pub api_secret_key: String,
    /// URL base de la API de datos de mercado (sin barra final).
    pub base_url: String,
    /// URL base de la API de negociación (sin barra final).
    pub trading_base_url: String,
    /// URL base del WebSocket de datos en vivo (sin barra final).
    pub stream_url: String,
    /// Feed por defecto al arrancar (se puede cambiar en la interfaz).
    pub feed: Feed,
    /// Ajuste de precios: raw, split, dividend o all.
    pub adjustment: String,
}

impl Config {
    /// Lee la configuración del entorno. Devuelve un mensaje de error listo para
    /// mostrar al usuario si falta algo o hay un valor no válido.
    pub fn from_env() -> Result<Self, String> {
        let key_id = first_env(&KEY_ID_VARS);
        let secret = first_env(&SECRET_KEY_VARS);
        let mut missing: Vec<&str> = Vec::new();
        if key_id.is_none() {
            missing.push(KEY_ID_VARS[0]);
        }
        if secret.is_none() {
            missing.push(SECRET_KEY_VARS[0]);
        }
        let (Some(key_id), Some(secret)) = (key_id, secret) else {
            return Err(credentials_help(&missing));
        };

        let base_url = env_or("ALPACA_DATA_BASE_URL", DEFAULT_BASE_URL);
        let trading_base_url = env_or("ALPACA_TRADING_BASE_URL", DEFAULT_TRADING_BASE_URL);
        let stream_url = env_or("ALPACA_STREAM_URL", DEFAULT_STREAM_URL);

        let feed = match std::env::var("ALPACA_FEED") {
            Ok(v) if !v.trim().is_empty() => Feed::from_env(&v)?,
            _ => Feed::Auto,
        };

        let adjustment = std::env::var("ALPACA_ADJUSTMENT")
            .ok()
            .map(|v| v.trim().to_ascii_lowercase())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_ADJUSTMENT.to_string());
        if !ADJUSTMENT_VALUES.contains(&adjustment.as_str()) {
            return Err(format!(
                "Valor no válido para ALPACA_ADJUSTMENT: «{adjustment}». Usa raw, split, dividend o all."
            ));
        }

        Ok(Self {
            api_key_id: key_id,
            api_secret_key: secret,
            base_url,
            trading_base_url,
            stream_url,
            feed,
            adjustment,
        })
    }
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().trim_end_matches('/').to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn first_env(names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        std::env::var(name)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    })
}

/// Texto de ayuda que se muestra cuando faltan las credenciales.
pub fn credentials_help(missing: &[&str]) -> String {
    format!(
        "No se encontraron las credenciales de Alpaca (falta: {}).\n\n\
         La aplicación las lee de las variables de entorno ALPACA_API_KEY_ID y \
         ALPACA_API_SECRET_KEY. La forma más sencilla es crear un archivo `.env` \
         en la carpeta del proyecto (junto a Cargo.toml), copiando el contenido de \
         `.env.example` y rellenando tus claves.\n\n\
         Puedes generar o copiar tus claves en https://app.alpaca.markets (sección \
         «API Keys», tanto de Paper Trading como de Live).\n\n\
         Después, vuelve a abrir la aplicación.",
        missing.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_help_lists_missing_variables() {
        let msg = credentials_help(&["ALPACA_API_KEY_ID", "ALPACA_API_SECRET_KEY"]);
        assert!(msg.contains("ALPACA_API_KEY_ID"));
        assert!(msg.contains("ALPACA_API_SECRET_KEY"));
        assert!(msg.contains(".env"));
    }
}
