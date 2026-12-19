//! Os discos onde o backup pode ser guardado.

use std::{env, ptr};

use windows_sys::Win32::{
    Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW},
    System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetErrorMode},
};

// Respostas de GetDriveTypeW
const REMOVIVEL: u32 = 2;
const FIXO: u32 = 3;

pub struct Disco {
    pub letra: char,
    pub nome: String,
    pub livre: u64,
    pub total: u64,
    pub removivel: bool,
    /// É o disco onde o Windows está instalado
    pub do_sistema: bool,
}

pub fn listar() -> Vec<Disco> {
    // Sem isto, um leitor de cartão vazio faria o Windows abrir uma janela de erro
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS) };
    let letras = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(|(i, _)| letras & (1 << i) != 0)
        .filter_map(|(_, letra)| ler(letra))
        .collect()
}

fn ler(letra: char) -> Option<Disco> {
    let raiz: Vec<u16> = format!("{letra}:\\\0").encode_utf16().collect();
    let tipo = unsafe { GetDriveTypeW(raiz.as_ptr()) };
    if tipo != REMOVIVEL && tipo != FIXO {
        return None;
    }

    let (mut livre, mut total) = (0, 0);
    if unsafe { GetDiskFreeSpaceExW(raiz.as_ptr(), &mut livre, &mut total, ptr::null_mut()) } == 0 {
        return None; // sem cartão, sem formatação ou bloqueado
    }

    let mut nome = [0u16; 64];
    unsafe {
        GetVolumeInformationW(
            raiz.as_ptr(), nome.as_mut_ptr(), nome.len() as u32,
            ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), 0,
        )
    };
    let fim = nome.iter().position(|&c| c == 0).unwrap_or(0);
    let mut nome = String::from_utf16_lossy(&nome[..fim]);
    if nome.is_empty() {
        nome = if tipo == REMOVIVEL { "Pendrive" } else { "Disco local" }.into();
    }

    let sistema = env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    Some(Disco {
        letra, nome, livre, total,
        removivel: tipo == REMOVIVEL,
        do_sistema: sistema.starts_with(letra),
    })
}

/// O disco mais indicado: um pendrive, depois o que tiver mais espaço. O do Windows
/// só é sugerido se não houver outro, porque é ele que será formatado.
pub fn sugerir(discos: &[Disco]) -> Option<usize> {
    (0..discos.len()).max_by_key(|&i| (!discos[i].do_sistema, discos[i].removivel, discos[i].livre))
}
