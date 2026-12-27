//! Interactive logout prompt handling.

use super::*;

pub(super) fn logout_in_tui(
    manager: &hilo_core::auth::AuthManager,
    provider: Option<String>,
    state: &mut TuiState,
    tx: &mpsc::UnboundedSender<UiEvent>,
) -> Result<()> {
    let selected = match provider {
        Some(provider) => provider,
        None => {
            let stored: Vec<_> = manager
                .status(None)?
                .into_iter()
                .filter(|status| status.stored_type.is_some())
                .collect();
            match stored.len() {
                0 => {
                    state.status = "no stored credentials".to_string();
                    return Ok(());
                }
                1 => stored[0].provider.clone(),
                _ => {
                    let options: Vec<AuthOption> = stored
                        .iter()
                        .map(|status| AuthOption::new(status.provider.clone(), status.name.clone()))
                        .collect();
                    let (respond, response) = oneshot::channel();
                    state.open_auth_prompt(
                        AuthPrompt::select("Select a provider to log out of:", options, None),
                        respond,
                    );
                    let manager = manager.clone();
                    let tx = tx.clone();
                    tokio::spawn(async move {
                        let result = match response.await {
                            Ok(Ok(selected)) => {
                                manager.logout(&selected).map(|removed| (selected, removed))
                            }
                            Ok(Err(error)) => Err(error),
                            Err(_) => Err(HiloError::Auth("sign-out cancelled".to_string())),
                        };
                        let _ = tx.send(UiEvent::LogoutFinished(result));
                    });
                    return Ok(());
                }
            }
        }
    };
    let name = manager
        .status(Some(&selected))
        .ok()
        .and_then(|mut statuses| statuses.pop())
        .map(|status| status.name)
        .unwrap_or_else(|| selected.clone());
    let removed = manager.logout(&selected)?;
    if removed {
        state.status = format!("logged out of {name}");
        state.entries.push(state::TranscriptEntry::new(
            state::Speaker::System,
            format!("Logged out of {name}"),
        ));
    } else {
        state.status = format!("{name} had no stored credential");
    }
    Ok(())
}
