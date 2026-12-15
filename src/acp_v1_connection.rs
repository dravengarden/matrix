//! ACP v1 connection callbacks.
use super::direct_native::{DirectNativeActivity, handle};
use super::{
    Agent, AgentCommand, Arc, ClaudeSdkMessageNotification, Client, ClientState,
    CompleteElicitationNotification, ConnectionTo, CreateElicitationRequest, Error, NativeStart,
    PathBuf, RequestPermissionRequest, Result, SessionNotification, StartupPhase,
    complete_url_elicitation, handle_native_activity, handle_session_notification, mpsc, requests,
    run_v1_session, watch,
};
use agent_client_protocol::ConnectTo;

#[allow(clippy::too_many_lines)] // Keep the typed ACP notification and request registrations together.
pub(super) async fn connect(
    transport: impl ConnectTo<Client>,
    state: &Arc<ClientState>,
    start: NativeStart,
    cwd: PathBuf,
    cmd_rx: &mut mpsc::UnboundedReceiver<AgentCommand>,
    provider_id: &str,
    run_progress: &watch::Sender<StartupPhase>,
) -> Result<(), Error> {
    let notif_state = state.clone();
    let activity_state = state.clone();
    let direct_native_state = state.clone();
    let perm_state = state.clone();
    let elicit_state = state.clone();
    let complete_state = state.clone();
    let main_state = state.clone();
    let btw_state = Arc::clone(state);
    Client
        .v1()
        .name("cowboy")
        .on_receive_notification(
            async move |update: super::btw::Update, _: ConnectionTo<Agent>| {
                super::btw::update(&btw_state, update);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_notification(
            async move |notif: SessionNotification,
                        _cx: ConnectionTo<Agent>|
                        -> Result<(), Error> {
                handle_session_notification(&notif_state, &notif);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_notification(
            async move |notif: ClaudeSdkMessageNotification,
                        _cx: ConnectionTo<Agent>|
                        -> Result<(), Error> {
                handle_native_activity(&activity_state, &notif);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_notification(
            async move |notif: DirectNativeActivity, _cx: ConnectionTo<Agent>| {
                handle(&direct_native_state, &notif);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_notification(
            async move |notif: CompleteElicitationNotification,
                        _cx: ConnectionTo<Agent>|
                        -> Result<(), Error> {
                complete_url_elicitation(&complete_state, notif.elicitation_id.0.as_ref());
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |req: RequestPermissionRequest, responder, cx: ConnectionTo<Agent>| {
                let request_id = serde_json::to_string(responder.id())
                    .unwrap_or_else(|_| responder.id().to_string());
                requests::permission(
                    &perm_state,
                    &req,
                    request_id,
                    responder.cancellation(),
                    &cx.into_raw(),
                    move |result| match result {
                        Ok(value) => responder.respond(value),
                        Err(error) => responder.respond_with_error(error),
                    },
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: CreateElicitationRequest, responder, cx: ConnectionTo<Agent>| {
                let request_id = serde_json::to_string(responder.id())
                    .unwrap_or_else(|_| responder.id().to_string());
                requests::elicitation(
                    &elicit_state,
                    &req,
                    request_id,
                    responder.cancellation(),
                    &cx.into_raw(),
                    move |result| match result {
                        Ok(value) => responder.respond(value),
                        Err(error) => responder.respond_with_error(error),
                    },
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(transport, async move |cx: ConnectionTo<Agent>| {
            run_v1_session(
                &main_state,
                cx,
                start,
                cwd,
                cmd_rx,
                provider_id,
                run_progress,
            )
            .await
        })
        .await
}
