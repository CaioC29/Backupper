//! As pastas do usuário: onde ficam e quanto ocupam.

use std::{ffi::OsString, fs, os::windows::ffi::OsStringExt, path::{Path, PathBuf}, ptr};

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
    PASTAS
        .iter()
        .filter_map(|(nome, id)| Some((*nome, caminho(id)?)))
        .filter(|(_, caminho)| caminho.is_dir())
        .collect()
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

#[derive(Clone, Copy, Default)]
pub struct Medida {
    pub bytes: u64,
    /// Arquivos ou pastas que o Windows não deixou ler
    pub falhas: u32,
}

/// Soma o tamanho de tudo que há na pasta. `avisar` recebe a soma parcial a cada
/// pasta lida, para a tela mostrar o número crescendo.
pub fn medir(raiz: &Path, mut avisar: impl FnMut(Medida)) -> Medida {
    let mut medida = Medida::default();
    let mut pendentes = vec![raiz.to_path_buf()];
    while let Some(pasta) = pendentes.pop() {
        let Ok(itens) = fs::read_dir(&pasta) else {
            medida.falhas += 1;
            continue;
        };
        for item in itens {
            // No Windows, estes dados já vêm na listagem: não é preciso abrir cada arquivo
            let Some(dados) = item.ok().and_then(|i| Some((i.metadata().ok()?, i.path()))) else {
                medida.falhas += 1;
                continue;
            };
            let (dados, caminho) = dados;
            // Atalhos de pasta (junções) ficam de fora: contariam arquivos de outro lugar
            if dados.is_symlink() {
                continue;
            }
            if dados.is_dir() {
                pendentes.push(caminho);
            } else {
                medida.bytes += dados.len();
            }
        }
        avisar(medida);
    }
    medida
}
