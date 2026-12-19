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
    /// Formato antigo, comum em pendrives, que não aceita arquivos de mais de 4 GB
    pub fat32: bool,
    /// É o disco onde o Windows está instalado
    pub do_sistema: bool,
}

/// As letras em uso, uma por bit. É uma consulta instantânea, que serve para perceber
/// quando um disco é ligado ou retirado.
pub fn letras() -> u32 {
    unsafe { GetLogicalDrives() }
}

pub fn listar() -> Vec<Disco> {
    // Sem isto, um leitor de cartão vazio faria o Windows abrir uma janela de erro
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS) };
    let letras = letras();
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

    let (mut nome, mut formato) = ([0u16; 64], [0u16; 16]);
    unsafe {
        GetVolumeInformationW(
            raiz.as_ptr(), nome.as_mut_ptr(), nome.len() as u32,
            ptr::null_mut(), ptr::null_mut(), ptr::null_mut(),
            formato.as_mut_ptr(), formato.len() as u32,
        )
    };
    let texto = |t: &[u16]| String::from_utf16_lossy(t.split(|&c| c == 0).next().unwrap());
    let mut nome = texto(&nome);
    if nome.is_empty() {
        nome = if tipo == REMOVIVEL { "Pendrive" } else { "Disco local" }.into();
    }

    let sistema = env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    Some(Disco {
        letra, nome, livre, total,
        removivel: tipo == REMOVIVEL,
        fat32: texto(&formato).starts_with("FAT"),
        do_sistema: sistema.starts_with(letra),
    })
}

/// O disco mais indicado: um pendrive, depois o que tiver mais espaço. O do Windows
/// só é sugerido se não houver outro, porque é ele que será formatado.
pub fn sugerir(discos: &[Disco]) -> Option<char> {
    discos.iter().max_by_key(|d| (!d.do_sistema, d.removivel, d.livre)).map(|d| d.letra)
}
