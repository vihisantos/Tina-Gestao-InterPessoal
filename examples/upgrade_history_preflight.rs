//! Preparação explícita do histórico append-only antes da migration 023.
//!
//! Diagnóstico (somente leitura):
//!   cargo run --example upgrade_history_preflight -- <caminho-do-tina.db>
//!
//! Aplicação (somente com confirmação literal):
//!   cargo run --example upgrade_history_preflight -- <caminho-do-tina.db> \
//!     --apply --operator "nome" --reason "ticket/contexto" \
//!     --confirm "PREPARAR-HISTORICO-023-COM-BACKUP-VERIFICADO"
//!
//! O startup normal nunca chama esta ferramenta.

use std::env;
use std::path::PathBuf;

use tina::infra::upgrade_preflight::{diagnose, upgrade_with_history_preflight, PreflightOptions};

#[tokio::main]
async fn main() {
    let mut args = env::args().skip(1);
    let Some(raw_path) = args.next() else {
        eprintln!(
            "Uso: cargo run --example upgrade_history_preflight -- <tina.db> \
             [--apply --operator NOME --reason MOTIVO --confirm TEXTO]"
        );
        std::process::exit(64);
    };
    let path = PathBuf::from(raw_path);

    let mut apply = false;
    let mut operator: Option<String> = None;
    let mut reason: Option<String> = None;
    let mut confirmation: Option<String> = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--apply" => apply = true,
            "--operator" => operator = args.next(),
            "--reason" => reason = args.next(),
            "--confirm" => confirmation = args.next(),
            other => {
                eprintln!("argumento desconhecido: {other}");
                std::process::exit(64);
            }
        }
    }

    if !apply {
        match diagnose(&path).await {
            Ok(report) => {
                println!("versão mais recente no journal: {}", report.latest_version);
                println!("linhas de supervisão: {}", report.supervisor_rows);
                println!("linhas de movimentação: {}", report.assignment_rows);
                println!("trigger supervisor 006: {}", report.supervisor_trigger);
                println!("trigger movimentação 006: {}", report.assignment_trigger);
                println!("integrity_check: {}", report.integrity);
            }
            Err(err) => {
                eprintln!("FALHA NO DIAGNÓSTICO: {err}");
                std::process::exit(2);
            }
        }
        return;
    }

    let options = PreflightOptions {
        operator: operator.as_deref().unwrap_or(""),
        reason: reason.as_deref().unwrap_or(""),
        confirmation: confirmation.as_deref().unwrap_or(""),
    };

    match upgrade_with_history_preflight(&path, options).await {
        Ok(report) => {
            println!("upgrade concluído: {:?}", report.final_versions);
            println!("backup verificado: {}", report.backup_path.display());
            println!("auditoria id={}", report.attestation_id);
        }
        Err(err) => {
            eprintln!("FALHA NO PREFLIGHT: {err}");
            std::process::exit(2);
        }
    }
}
