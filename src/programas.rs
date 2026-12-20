//! A lista dos programas instalados, para saber o que instalar de novo depois de formatar.
//!
//! Só lê o registro do Windows, no mesmo lugar que a tela "Aplicativos instalados".

use std::ptr;

use windows_sys::{Win32::System::Registry::*, core::w};

struct Programa {
    nome: String,
    versao: String,
    fabricante: String,
}

/// Uma linha para cada programa, em ordem alfabética. None se não deu para ler a lista.
pub fn instalados() -> Option<Vec<String>> {
    // Os de 64 bits, os de 32 bits e os instalados só para este usuário
    let lugares = [
        (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
        (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
        (HKEY_CURRENT_USER, 0),
    ];
    let linhas = linhas(lugares.into_iter().flat_map(|(raiz, bits)| ler(raiz, bits)).collect());
    (!linhas.is_empty()).then_some(linhas)
}

/// Uma chave do registro aberta só para leitura, fechada sozinha quando sai de uso
struct Chave(HKEY);
impl Drop for Chave {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

fn ler(raiz: HKEY, bits: REG_SAM_FLAGS) -> Vec<Programa> {
    let caminho = w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall");
    let mut chave = ptr::null_mut();
    if unsafe { RegOpenKeyExW(raiz, caminho, 0, KEY_READ | bits, &mut chave) } != 0 {
        return vec![];
    }
    let chave = Chave(chave);
    let mut programas = vec![];
    for i in 0.. {
        let mut sub = [0u16; 256]; // o maior nome de chave tem 255 letras
        let mut tamanho = sub.len() as u32;
        let fim = unsafe {
            RegEnumKeyExW(
                chave.0, i, sub.as_mut_ptr(), &mut tamanho,
                ptr::null(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut(),
            )
        };
        if fim != 0 {
            break;
        }
        // O Windows também esconde estes: peças de outros programas e atualizações
        let escondido = numero(&chave, &sub, w!("SystemComponent")) == Some(1)
            || valor(&chave, &sub, w!("ParentKeyName")).is_some();
        if let Some(nome) = valor(&chave, &sub, w!("DisplayName")).filter(|_| !escondido) {
            programas.push(Programa {
                nome,
                versao: valor(&chave, &sub, w!("DisplayVersion")).unwrap_or_default(),
                fabricante: valor(&chave, &sub, w!("Publisher")).unwrap_or_default(),
            });
        }
    }
    programas
}

/// Lê um texto do registro. `sub` e `nome` terminam em zero, como o Windows exige.
fn valor(chave: &Chave, sub: &[u16], nome: *const u16) -> Option<String> {
    let mut texto = [0u16; 1024];
    let mut bytes = size_of_val(&texto) as u32;
    let resposta = unsafe {
        RegGetValueW(
            chave.0, sub.as_ptr(), nome, RRF_RT_REG_SZ,
            ptr::null_mut(), texto.as_mut_ptr() as _, &mut bytes,
        )
    };
    (resposta == 0).then(|| String::from_utf16_lossy(texto.split(|&c| c == 0).next().unwrap()))
}

fn numero(chave: &Chave, sub: &[u16], nome: *const u16) -> Option<u32> {
    let (mut numero, mut bytes) = (0u32, 4u32);
    let resposta = unsafe {
        RegGetValueW(
            chave.0, sub.as_ptr(), nome, RRF_RT_REG_DWORD,
            ptr::null_mut(), &mut numero as *mut _ as _, &mut bytes,
        )
    };
    (resposta == 0).then_some(numero)
}

fn linhas(programas: Vec<Programa>) -> Vec<String> {
    let limpar = |texto: &str| texto.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut linhas: Vec<String> = programas
        .iter()
        .map(|p| (limpar(&p.nome), limpar(&p.versao), limpar(&p.fabricante)))
        .filter(|(nome, _, _)| !nome.is_empty())
        .map(|(mut linha, versao, fabricante)| {
            if !versao.is_empty() && !linha.contains(&versao) {
                linha += &format!(" {versao}");
            }
            if !fabricante.is_empty() {
                linha += &format!(" ({fabricante})");
            }
            linha
        })
        .collect();
    linhas.sort_by_cached_key(|linha| linha.to_lowercase());
    linhas.dedup();
    linhas
}

/// O arquivo que vai na pasta do backup. Serve para quem formata e para o dono do PC.
pub fn texto(pc: &str, data: &str, linhas: &[String]) -> String {
    let aviso = "\
Use esta lista para saber o que instalar de novo.
Ela é só uma lista: os programas NÃO foram copiados.

Alguns programas podem não aparecer aqui:
  - os que abrem direto de uma pasta, sem instalação
  - os da Microsoft Store
  - os instalados só para outro usuário do PC";
    format!("\u{feff}Programas instalados em {pc}, em {data}\n\n{aviso}\n\n{}\n", linhas.join("\n"))
        .replace('\n', "\r\n")
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn cada_programa_vira_uma_linha_em_ordem_e_sem_repetir() {
        let programa = |nome: &str, versao: &str, fabricante: &str| Programa {
            nome: nome.into(), versao: versao.into(), fabricante: fabricante.into(),
        };
        let lista = linhas(vec![
            programa("VLC", "3.0", "VideoLAN"),
            programa("7-Zip 24.08 (x64)", "24.08", "Igor Pavlov"), // a versão já está no nome
            programa("  adobe\r\nReader ", "", ""),
            programa("VLC", "3.0", "VideoLAN"), // o registro às vezes repete
            programa("   ", "1.0", "Ninguém"),
        ]);
        assert_eq!(lista, ["7-Zip 24.08 (x64) (Igor Pavlov)", "adobe Reader", "VLC 3.0 (VideoLAN)"]);
    }

    #[test]
    fn o_arquivo_avisa_que_os_programas_nao_foram_copiados() {
        let texto = texto("PC-DA-SALA", "2026-12-20", &["VLC 3.0 (VideoLAN)".into()]);
        assert!(texto.starts_with("\u{feff}Programas instalados em PC-DA-SALA, em 2026-12-20\r\n"));
        let aviso = texto.find("NÃO foram copiados").unwrap();
        assert!(aviso < texto.find("VLC 3.0 (VideoLAN)\r\n").unwrap(), "o aviso vem antes da lista");
        assert!(texto.contains("sem instalação"));
    }

    #[test]
    fn le_os_programas_deste_pc() {
        assert!(!instalados().unwrap().is_empty());
    }
}
