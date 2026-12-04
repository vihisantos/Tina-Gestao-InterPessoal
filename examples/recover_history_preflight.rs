//! Recuperação explícita de um preflight 023 interrompido.
//!
//! O startup normal nunca chama esta ferramenta.
//!
//! ```powershell
//! cargo run --example recover_history_preflight -- "C:\caminho\para\tina.db" `
//!   --operator "nome" --reason "TICKET-123" `
//!   --confirm "RECUPERAR-PREFLIGHT-023-COM-BACKUP-VERIFICADO"
//! ```

use std::env;
use std::path::PathBuf;

use tina::infra::upgrade_preflight::{
    interrupted_marker_path, recover_interrupted_preflight, RecoveryOptions,
};

#[tokio::main]
async fn main() {
    let mut args = env::args().skip(1);
    let Some(raw_path) = args.next() else {
        eprintln!(
            "Uso: cargo run --example recover_history_preflight -- <tina.db> \
             --operator NOME --reason MOTIVO --confirm TEXTO"
        );
        std::process::exit(64);
    };
    let path = PathBuf::from(raw_path);

    let Some(marker_path) = interrupted_marker_path(&path) else {
        eprintln!("nenhum marcador de preflight interrompido encontrado; nada a recuperar");
        return;
    };
    println!("marcador encontrado: {}", marker_path.display());

    let mut operator = None;
    let mut reason = None;
    let mut confirmation = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--operator" => operator = args.next(),
            "--reason" => reason = args.next(),
            "--confirm" => confirmation = args.next(),
            other => {
                eprintln!("argumento desconhecido: {other}");
                std::process::exit(64);
            }
        }
    }

    let options = RecoveryOptions {
        operator: operator.as_deref().unwrap_or(""),
        reason: reason.as_deref().unwrap_or(""),
        confirmation: confirmation.as_deref().unwrap_or(""),
    };

    match recover_interrupted_preflight(&path, options).await {
        Ok(report) => {
            println!("proteção append-only restaurada");
            println!("journal final: {:?}", report.final_versions);
            println!("upgrade completo: {}", report.upgrade_complete);
            println!("backup verificado: {}", report.backup_path.display());
            println!("auditoria id={}", report.attestation_id);
        }
        Err(err) => {
            eprintln!("FALHA NA RECUPERAÇÃO: {err}");
            std::process::exit(2);
        }
    }
}
