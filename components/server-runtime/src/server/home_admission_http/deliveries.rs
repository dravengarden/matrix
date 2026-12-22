//! Parked actor input, for the operator on the Home's own host.
use super::*;

const LIMIT: usize = 100;

pub(super) async fn list(LocalDeploy(service): LocalDeploy) -> Reply {
    let backend = service.home.lock().await.service.clone();
    let parked = blocking(move || backend.parked_deliveries(LIMIT)).await?;
    Ok(reply(StatusCode::OK, json!({"parked": parked})))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Resolution {
    Retry,
    Discard,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Resolve {
    id: i64,
    action: Resolution,
}

pub(super) async fn resolve(
    LocalDeploy(service): LocalDeploy,
    body: Result<Json<Resolve>, JsonRejection>,
) -> Reply {
    let Json(Resolve { id, action }) = body?;
    let backend = service.home.lock().await.service.clone();
    let retry = matches!(action, Resolution::Retry);
    if !blocking(move || backend.resolve_parked(id, retry)).await? {
        return Err(ApiError(StatusCode::NOT_FOUND, "delivery_not_parked"));
    }
    Ok(reply(StatusCode::OK, json!({"id": id})))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(anyhow::Error::from)
        .flatten()
        .map_err(ApiError::turn)
}
