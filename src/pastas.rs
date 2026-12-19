//! As pastas do usuário: onde ficam e quanto ocupam.

use std::{
    ffi::OsString,
    fs::{self, Metadata},
    io,
    os::windows::{ffi::OsStringExt, fs::MetadataExt},
    path::{Path, PathBuf},
    ptr,
};

use windows_sys::{
    Win32::{System::Com::CoTaskMemFree, UI::Shell::*},
    core::GUID,
};

/// Nome na tela e o código que o Windows usa para cada pasta. A posição na lista é
/// também a do ícone (veja `Icones` em ui/janela.slint).
const PASTAS: [(&str, GUID); 6] = [
    ("Área de Trabalho", FOLDERID_Desktop),
    ("Documentos", FOLDERID_Documents),
    ("Downloads", FOLDERID_Downloads),
    ("Imagens", FOLDERID_Pictures),
    ("Vídeos", FOLDERID_Videos),
    ("Músicas", FOLDERID_Music),
];

pub fn do_usuario() -> Vec<(&'static str, PathBuf)> {
    let onde = |nome: &str, id| match pasta_de_teste() {
        Some(teste) => Some(teste.join(nome)),
        None => caminho(id),
    };
    PASTAS
        .iter()
        .filter_map(|(nome, id)| Some((*nome, onde(nome, id)?)))
        .filter(|(_, caminho)| caminho.is_dir())
        .collect()
}

/// Só existe quando compilado com `--features teste` (veja Cargo.toml)
pub fn pasta_de_teste() -> Option<PathBuf> {
    if cfg!(feature = "teste") { Some(std::env::var_os("BACKUPPER_TESTE")?.into()) } else { None }
}

/// Pergunta ao Windows onde a pasta está. Não dá para supor que é
/// C:\Users\Fulano\Documents: o OneDrive ou o próprio usuário podem tê-la movido.
fn caminho(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let mut texto = ptr::null_mut();
        let resultado = SHGetKnownFolderPath(id, 0, ptr::null_mut(), &mut texto);
        let caminho = (resultado == 0).then(|| {
            let tamanho = (0..).take_while(|&i| *texto.add(i) != 0).count();
            PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(texto, tamanho)))
        });
        CoTaskMemFree(texto as _);
        caminho
    }
}

/// O que `percorrer` encontra pelo caminho.
pub enum Item {
    Pasta(PathBuf),
    Arquivo(PathBuf, Metadata),
    /// Arquivo do OneDrive que só existe na nuvem: copiá-lo obrigaria a baixá-lo, e
    /// formatar o PC não o apaga
    NaNuvem,
    Falha(PathBuf, io::Error),
}

/// Passa por tudo que há dentro da pasta. `ver` devolve false para parar no meio.
/// Atalhos de pasta (junções e links) ficam de fora: levariam a arquivos de outro lugar.
/// `menos` é uma pasta a ignorar: a do próprio backup, que pode estar dentro da `raiz`.
pub fn percorrer(raiz: &Path, menos: Option<&Path>, mut ver: impl FnMut(Item) -> bool) {
    let mut pendentes = vec![raiz.to_path_buf()];
    while let Some(pasta) = pendentes.pop() {
        let itens = match fs::read_dir(&pasta) {
            Ok(itens) => itens,
            Err(erro) => {
                if !ver(Item::Falha(pasta, erro)) {
                    return;
                }
                continue;
            }
        };
        if !ver(Item::Pasta(pasta.clone())) {
            return;
        }
        for item in itens {
            // No Windows, os dados já vêm na listagem: não é preciso abrir cada arquivo
            let achado = match item.and_then(|i| Ok((i.path(), i.metadata()?))) {
                Err(erro) => Item::Falha(pasta.clone(), erro),
                Ok((_, dados)) if dados.is_symlink() => continue,
                Ok((caminho, dados)) if dados.is_dir() => {
                    if menos != Some(&caminho) {
                        pendentes.push(caminho);
                    }
                    continue;
                }
                Ok((_, dados)) if so_na_nuvem(&dados) => Item::NaNuvem,
                Ok((caminho, dados)) => Item::Arquivo(caminho, dados),
            };
            if !ver(achado) {
                return;
            }
        }
    }
}

fn so_na_nuvem(dados: &Metadata) -> bool {
    const OFFLINE: u32 = 0x1000;
    const BAIXAR_AO_ABRIR: u32 = 0x40_0000; // FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
    dados.file_attributes() & (OFFLINE | BAIXAR_AO_ABRIR) != 0
}

#[derive(Clone, Copy, Default)]
pub struct Medida {
    pub bytes: u64,
    /// Arquivos ou pastas que o Windows não deixou ler
    pub falhas: u32,
    /// Tamanho do maior arquivo (pendrives em FAT32 não aceitam mais de 4 GB)
    pub maior: u64,
}

/// Soma o tamanho de tudo que há na pasta. `avisar` recebe a soma parcial a cada
/// pasta lida, para a tela mostrar o número crescendo.
pub fn medir(raiz: &Path, mut avisar: impl FnMut(Medida)) -> Medida {
    let mut medida = Medida::default();
    percorrer(raiz, None, |item| {
        match item {
            Item::Pasta(_) => avisar(medida),
            Item::Arquivo(_, dados) => {
                medida.bytes += dados.len();
                medida.maior = medida.maior.max(dados.len());
            }
            Item::NaNuvem => {}
            Item::Falha(..) => medida.falhas += 1,
        }
        true
    });
    medida
}
