//! Actor input that is parked or held, for the operator on the Home's own host.
use super::*;

const LIMIT: usize = 100;

pub(super) async fn list(LocalDeploy(service): LocalDeploy) -> Reply {
    let backend = service.home.lock().await.service.clone();
    let (parked, held, untold) = blocking(move || {
        let parked = backend.parked_deliveries(LIMIT)?;
        Ok((parked, backend.held()?, backend.untold()?))
    })
    .await?;
    let held: Vec<_> = held
        .into_iter()
        .map(|(hold, waiting)| {
            json!({
                "id": hold.id,
                "reason": hold.reason.as_str(),
                "actor": hold.actor,
                "source": hold.source,
                "points": hold.points,
                "held_at_ms": hold.held_at_ms,
                "until_ms": hold.until_ms,
                "enforced": hold.enforced,
                "waiting": waiting,
            })
        })
        .collect();
    // Alarms that Hermes has not accepted. They are tried again until it does.
    let untold: Vec<_> = untold
        .into_iter()
        .map(|alarm| {
            json!({
                "id": alarm.id,
                "reason": alarm.reason,
                "operation": alarm.operation,
                "held_at_ms": alarm.held_at_ms,
                "enforced": alarm.enforced,
            })
        })
        .collect();
    Ok(reply(
        StatusCode::OK,
        json!({"parked": parked, "held": held, "untold": untold}),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Resolution {
    Retry,
    Discard,
    /// `id` is one of `held`.
    Release,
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
    let (done, gone) = match action {
        Resolution::Release => (
            blocking(move || backend.release_hold(id)).await?,
            "not_held",
        ),
        Resolution::Retry | Resolution::Discard => {
            let retry = matches!(action, Resolution::Retry);
            (
                blocking(move || backend.resolve_parked(id, retry)).await?,
                "delivery_not_parked",
            )
        }
    };
    if !done {
        return Err(ApiError(StatusCode::NOT_FOUND, gone));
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
