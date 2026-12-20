//! Aviso de versão nova: consulta as Releases do GitHub e compara com a deste programa.
//!
//! O programa só avisa e abre a página de download; ele não se atualiza sozinho.

use std::{ffi::c_void, ptr};

use windows_sys::{Win32::Networking::WinHttp::*, w};

use crate::pastas;

const PAGINA: &str = "https://github.com/CaioC29/Backupper/releases/tag/v";

pub fn atual() -> String {
    if cfg!(feature = "teste") && let Ok(falsa) = std::env::var("BACKUPPER_VERSAO") {
        return falsa;
    }
    env!("CARGO_PKG_VERSION").into()
}

/// A versão mais nova que esta, se houver. Sem internet ou com qualquer erro, None.
pub fn procurar() -> Option<String> {
    mais_nova(&atual(), &versoes_na_resposta(&consultar()?))
}

/// Abre a página da versão no navegador.
pub fn abrir_pagina(versao: &str) {
    if chave(versao).is_some() {
        pastas::abrir(format!("{PAGINA}{versao}")); // só com um número de versão de verdade
    }
}

/// Transforma "1.0.0-beta.2" em algo que dá para comparar com < e >. A ordem fica:
/// 1.0.0-beta.1 < 1.0.0-beta.2 < 1.0.0-rc.1 < 1.0.0 < 1.0.1
fn chave(versao: &str) -> Option<([u32; 3], bool, String, u32)> {
    let (numeros, etapa) = match versao.split_once('-') {
        Some((numeros, etapa)) => (numeros, Some(etapa)),
        None => (versao, None),
    };
    let numeros: Vec<u32> = numeros.split('.').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    let numeros = numeros.try_into().ok()?;
    let Some(etapa) = etapa else { return Some((numeros, true, String::new(), 0)) };
    let (nome, n) = etapa.split_once('.')?;
    let nome_valido = !nome.is_empty() && nome.chars().all(|c| c.is_ascii_lowercase());
    nome_valido.then_some((numeros, false, nome.into(), n.parse().ok()?))
}

/// Só quem usa uma versão beta é avisado de outras betas.
fn mais_nova(atual: &str, versoes: &[String]) -> Option<String> {
    let minha = chave(atual)?;
    let usa_beta = atual.contains('-');
    versoes
        .iter()
        .filter(|v| usa_beta || !v.contains('-'))
        .filter_map(|v| Some((chave(v)?, v)))
        .filter(|(chave, _)| *chave > minha)
        .max()
        .map(|(_, v)| v.clone())
}

/// Tira os "tag_name" da resposta em JSON. Dentro de um texto, o JSON escreve as aspas como
/// \", então esta busca não se confunde com o que estiver escrito nas novidades.
fn versoes_na_resposta(json: &str) -> Vec<String> {
    json.split("\"tag_name\"")
        .skip(1)
        .filter_map(|resto| resto.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?.split('"').next())
        .filter_map(|tag| tag.strip_prefix('v'))
        .map(String::from)
        .collect()
}

/// Uma conexão do WinHTTP, fechada sozinha quando sai de uso
struct Conexao(*mut c_void);
impl Conexao {
    fn nova(conexao: *mut c_void) -> Option<Self> {
        (!conexao.is_null()).then_some(Conexao(conexao))
    }
}
impl Drop for Conexao {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Pede a lista de Releases ao GitHub, usando a conexão de internet do próprio Windows.
fn consultar() -> Option<String> {
    const LIMITE: usize = 4 * 1024 * 1024;
    unsafe {
        let sessao = Conexao::nova(WinHttpOpen(
            w!("Backupper"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, ptr::null(), ptr::null(), 0,
        ))?;
        WinHttpSetTimeouts(sessao.0, 10_000, 10_000, 10_000, 10_000);
        let servidor = Conexao::nova(WinHttpConnect(sessao.0, w!("api.github.com"), 443, 0))?;
        let pedido = Conexao::nova(WinHttpOpenRequest(
            servidor.0, w!("GET"), w!("/repos/CaioC29/Backupper/releases?per_page=30"),
            ptr::null(), ptr::null(), ptr::null(), WINHTTP_FLAG_SECURE,
        ))?;
        if WinHttpSendRequest(pedido.0, ptr::null(), 0, ptr::null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(pedido.0, ptr::null_mut()) == 0
        {
            return None;
        }
        let (mut codigo, mut tamanho) = (0u32, 4u32);
        WinHttpQueryHeaders(
            pedido.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, ptr::null(),
            &mut codigo as *mut _ as _, &mut tamanho, ptr::null_mut(),
        );
        if codigo != 200 {
            return None;
        }
        let (mut resposta, mut bloco) = (vec![], [0u8; 8192]);
        loop {
            let mut lidos = 0;
            if WinHttpReadData(pedido.0, bloco.as_mut_ptr() as _, bloco.len() as u32, &mut lidos) == 0
                || resposta.len() > LIMITE
            {
                return None;
            }
            if lidos == 0 {
                return String::from_utf8(resposta).ok();
            }
            resposta.extend_from_slice(&bloco[..lidos as usize]);
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn nova(atual: &str, versoes: &[&str]) -> Option<String> {
        mais_nova(atual, &versoes.iter().map(|v| v.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn escolhe_a_versao_certa() {
        let todas = ["1.0.0-beta.2", "1.0.0-beta.10", "1.0.0", "1.1.0-beta.1", "0.9.0", "estranha", "9.9"];
        assert_eq!(nova("1.0.0-beta.2", &["1.0.0-beta.1", "1.0.0-beta.2"]), None);
        assert_eq!(nova("1.0.0-beta.2", &["1.0.0-beta.2", "1.0.0-beta.10"]).unwrap(), "1.0.0-beta.10");
        assert_eq!(nova("1.0.0-beta.2", &["1.0.0-beta.10", "1.0.0"]).unwrap(), "1.0.0");
        assert_eq!(nova("1.0.0-beta.2", &todas).unwrap(), "1.1.0-beta.1");
        assert_eq!(nova("1.0.0", &todas), None); // quem usa a versão final não vê betas
        assert_eq!(nova("1.0.0", &["1.0.1", "1.0.2-beta.1"]).unwrap(), "1.0.1");
    }

    #[test]
    fn le_a_resposta_do_github() {
        let json = r#"[{"tag_name": "v1.0.0", "body": "cite \"tag_name\": \"v9.0.0\" aqui"}, {"tag_name":"v0.9.0"}]"#;
        assert_eq!(versoes_na_resposta(json), ["1.0.0", "0.9.0"]);
    }

    /// Usa a internet, então só roda quando pedido: cargo test -- --ignored
    #[test]
    #[ignore]
    fn consulta_de_verdade() {
        assert!(versoes_na_resposta(&consultar().unwrap()).contains(&"1.0.0-beta.1".to_string()));
    }
}
