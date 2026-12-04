//! Diagnóstico e compatibilidade explícita da `001_initial.sql` histórica.
//!
//! Diagnóstico (somente leitura):
//!   cargo run --example upgrade_legacy_001 -- <caminho-do-tina.db>
//!
//! Aplicação (somente com confirmação literal):
//!   cargo run --example upgrade_legacy_001 -- <caminho-do-tina.db> \
//!     --apply --operator "nome" --reason "ticket/contexto" \
//!     --confirm "APLICAR-COMPATIBILIDADE-001-COM-BACKUP-VERIFICADO"
//!
//! O startup normal nunca chama esta ferramenta. Ela não apaga dados, não
//! aceita SQL do operador e não é um "reparo automático".

use std::env;
use std::path::PathBuf;

use tina::infra::legacy_001::{apply_compatibility, diagnose, CompatibilityOptions};

#[tokio::main]
async fn main() {
    let mut args = env::args().skip(1);
    let Some(raw_path) = args.next() else {
        eprintln!(
            "Uso: cargo run --example upgrade_legacy_001 -- <tina.db> \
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
                println!("status: {:?}", report.status);
                println!("checksum registrado: {:?}", report.stored_checksum);
                println!("checksum incorporado: {}", report.embedded_checksum);
                println!("departments.status: {}", report.departments_status_column);
                println!("positions.status: {}", report.positions_status_column);
                println!(
                    "idx_departments_status: {}",
                    report.departments_status_index
                );
                println!("idx_positions_status: {}", report.positions_status_index);
                println!("integrity_check: {}", report.integrity);
                println!("tabelas: {}", report.table_counts.len());
                if report.status.is_eligible() {
                    println!(
                        "Elegível para compatibilidade explícita. Use --apply com confirmação literal."
                    );
                }
            }
            Err(err) => {
                eprintln!("FALHA NO DIAGNÓSTICO: {err}");
                std::process::exit(2);
            }
        }
        return;
    }

    let options = CompatibilityOptions {
        operator: operator.as_deref().unwrap_or(""),
        reason: reason.as_deref().unwrap_or(""),
        confirmation: confirmation.as_deref().unwrap_or(""),
    };

    match apply_compatibility(&path, options).await {
        Ok(report) => {
            println!("compatibilidade aplicada: {:?}", report.diagnostic.status);
            println!("DDL aplicado: {}", report.applied_ddl);
            println!("backup verificado: {}", report.backup_path.display());
            println!("auditoria id={}", report.attestation_id);
            println!(
                "Próximo passo: iniciar a Tina normalmente para aplicar as migrations 2 em diante."
            );
        }
        Err(err) => {
            eprintln!("FALHA NA COMPATIBILIDADE: {err}");
            std::process::exit(2);
        }
    }
}
