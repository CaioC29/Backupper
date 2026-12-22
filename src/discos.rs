//! Os discos onde o backup pode ser guardado.

use std::{
    env,
    fs::OpenOptions,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    ptr, slice,
};

use windows_sys::Win32::{
    Storage::FileSystem::{
        BusTypeFileBackedVirtual, BusTypeUsb, GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives,
        GetVolumeInformationW,
    },
    System::{
        Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetErrorMode},
        IO::DeviceIoControl,
        Ioctl::{
            DISK_EXTENT, IOCTL_STORAGE_CHECK_VERIFY2, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery,
            STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY, StorageDeviceProperty, VOLUME_DISK_EXTENTS,
        },
    },
};

// Respostas de GetDriveTypeW
const REMOVIVEL: u32 = 2;
const FIXO: u32 = 3;

/// A pergunta "em quais discos físicos esta letra está?". A windows-sys não traz este código
const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x56_0000;

/// O que acontece com um backup guardado no disco quando o PC for formatado
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Risco {
    Nenhum,
    /// Não dá para saber onde ele fica: pode ser só um apelido para uma pasta do C:
    Desconhecido,
    /// É uma divisão do mesmo disco físico do Windows: some se o disco inteiro for apagado
    MesmoDisco,
    /// É o disco onde o Windows está instalado: some com certeza
    DiscoDoWindows,
}

pub struct Disco {
    pub letra: char,
    pub nome: String,
    pub livre: u64,
    pub total: u64,
    /// Pendrive, cartão ou HD externo
    pub removivel: bool,
    /// Formato antigo, comum em pendrives, que não aceita arquivos de mais de 4 GB
    pub fat32: bool,
    pub risco: Risco,
}

/// As letras em uso, uma por bit. É uma consulta rápida, que serve para perceber quando um
/// disco é ligado ou retirado.
pub fn letras() -> u32 {
    com_algo_dentro(unsafe { GetLogicalDrives() }, |letra| {
        tipo(letra) == REMOVIVEL && perguntar(letra, IOCTL_STORAGE_CHECK_VERIFY2, &()).is_none()
    })
}

/// Tira as letras dos leitores de cartão vazios, que existem mesmo sem cartão. A: e B: ficam
/// como estão: perguntar a um disquete liga o motor dele.
fn com_algo_dentro(letras: u32, vazio: impl Fn(char) -> bool) -> u32 {
    ('C'..='Z').zip(2..).fold(letras, |letras, (letra, i)| {
        if letras & (1 << i) != 0 && vazio(letra) { letras & !(1 << i) } else { letras }
    })
}

fn tipo(letra: char) -> u32 {
    let raiz: Vec<u16> = format!("{letra}:\\\0").encode_utf16().collect();
    unsafe { GetDriveTypeW(raiz.as_ptr()) }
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
    let tipo = tipo(letra);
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

    // Para o Windows, um HD externo é fixo
    let removivel = tipo == REMOVIVEL || ligacao(letra) == Some(BusTypeUsb);
    Some(Disco {
        letra, nome, livre, total,
        removivel,
        fat32: texto(&formato).starts_with("FAT"),
        risco: risco(letra, letra_do_windows(), removivel, discos_fisicos),
    })
}

fn letra_do_windows() -> char {
    env::var("SystemDrive").ok().and_then(|disco| disco.chars().next()).unwrap_or('C')
}

/// `fisicos` diz em quais discos físicos uma letra está. Vazio, se não der para saber: aí, só
/// um disco removível é seguro, porque com certeza fica fora do PC.
fn risco(letra: char, do_windows: char, removivel: bool, fisicos: impl Fn(char) -> Vec<u32>) -> Risco {
    if letra == do_windows {
        return Risco::DiscoDoWindows;
    }
    let (os_da_letra, os_do_windows) = (fisicos(letra), fisicos(do_windows));
    if os_da_letra.iter().any(|disco| os_do_windows.contains(disco)) {
        Risco::MesmoDisco
    } else if !removivel && (os_da_letra.is_empty() || os_do_windows.is_empty()) {
        Risco::Desconhecido
    } else {
        Risco::Nenhum
    }
}

/// O número de cada disco físico em que a letra está: quase sempre um só. Vazio, se o
/// Windows não disser.
fn discos_fisicos(letra: char) -> Vec<u32> {
    // Um disco virtual é um arquivo, que pode muito bem estar no C:
    if ligacao(letra) == Some(BusTypeFileBackedVirtual) {
        return vec![];
    }
    let Some(resposta) = perguntar(letra, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &()) else { return vec![] };
    let volume = resposta.as_ptr() as *const VOLUME_DISK_EXTENTS;
    unsafe {
        let pedacos = &raw const (*volume).Extents as *const DISK_EXTENT;
        let pedacos = slice::from_raw_parts(pedacos, (*volume).NumberOfDiskExtents as usize);
        pedacos.iter().map(|pedaco| pedaco.DiskNumber).collect()
    }
}

/// Como o disco está ligado ao PC: por USB, por exemplo.
fn ligacao(letra: char) -> Option<i32> {
    let pergunta = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty, QueryType: PropertyStandardQuery, AdditionalParameters: [0],
    };
    perguntar(letra, IOCTL_STORAGE_QUERY_PROPERTY, &pergunta)
        .map(|resposta| unsafe { (*(resposta.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR)).BusType })
}

/// Faz uma pergunta ao Windows sobre o disco. Não lê nem grava nada nele. A resposta vem em
/// u64 para a memória ficar alinhada, e nela cabem 21 pedaços de disco.
fn perguntar<T>(letra: char, codigo: u32, pergunta: &T) -> Option<[u64; 64]> {
    // Com acesso 0, dá para perguntar sem ser administrador
    let volume = OpenOptions::new().access_mode(0).open(format!(r"\\.\{letra}:")).ok()?;
    let mut resposta = [0u64; 64];
    let mut bytes = 0;
    let ok = unsafe {
        DeviceIoControl(
            volume.as_raw_handle(), codigo, pergunta as *const T as _, size_of::<T>() as u32,
            resposta.as_mut_ptr() as _, size_of_val(&resposta) as u32, &mut bytes, ptr::null_mut(),
        )
    };
    (ok != 0).then_some(resposta)
}

/// O disco mais indicado: um pendrive, depois o que tiver mais espaço. O do Windows nunca é
/// sugerido, porque é ele que será formatado: só vai para lá quem escolher.
pub fn sugerir(discos: &[Disco]) -> Option<char> {
    discos.iter().filter(|d| d.risco == Risco::Nenhum).max_by_key(|d| (d.removivel, d.livre)).map(|d| d.letra)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn leitor_de_cartao_vazio_nao_conta_como_disco() {
        let (a, c, e) = (1 << 0, 1 << 2, 1 << 4);
        assert_eq!(com_algo_dentro(a | c | e, |letra| letra == 'E'), a | c);
        assert_eq!(com_algo_dentro(a | c | e, |_| false), a | c | e);
        // Um disquete faria barulho a cada pergunta: A: e B: ficam em paz
        assert_eq!(com_algo_dentro(a | c, |letra| letra == 'A'), a | c);
    }

    fn disco(letra: char, risco: Risco, removivel: bool, livre: u64) -> Disco {
        Disco { letra, nome: "Disco".into(), livre, total: 1000, removivel, fat32: false, risco }
    }

    #[test]
    fn nunca_sugere_um_disco_que_some_ao_formatar() {
        let windows = || disco('C', Risco::DiscoDoWindows, false, 900);
        let divisao = || disco('D', Risco::MesmoDisco, false, 800);
        assert_eq!(sugerir(&[windows()]), None);
        assert_eq!(sugerir(&[windows(), divisao(), disco('S', Risco::Desconhecido, false, 900)]), None);
        assert_eq!(sugerir(&[windows(), divisao(), disco('E', Risco::Nenhum, false, 10)]), Some('E'));
    }

    #[test]
    fn prefere_o_pendrive_e_depois_o_que_tem_mais_espaco() {
        let (menor, maior) = (disco('D', Risco::Nenhum, false, 100), disco('E', Risco::Nenhum, false, 500));
        let pendrive = disco('F', Risco::Nenhum, true, 10);
        assert_eq!(sugerir(&[maior, menor]), Some('E'));
        let maior = disco('E', Risco::Nenhum, false, 500);
        assert_eq!(sugerir(&[pendrive, maior]), Some('F'));
    }

    #[test]
    fn percebe_uma_divisao_do_disco_do_windows() {
        // C: e D: no disco 0, E: no 1, F: espalhado pelos dois; de G: e H: não dá para saber
        let fisicos = |letra| match letra {
            'C' | 'D' => vec![0],
            'E' => vec![1],
            'F' => vec![1, 0],
            _ => vec![],
        };
        let removivel = |letra| letra == 'H';
        let risco = |letra| risco(letra, 'C', removivel(letra), fisicos);
        assert_eq!(risco('C'), Risco::DiscoDoWindows);
        assert_eq!(risco('D'), Risco::MesmoDisco);
        assert_eq!(risco('E'), Risco::Nenhum);
        assert_eq!(risco('F'), Risco::MesmoDisco);
        assert_eq!(risco('G'), Risco::Desconhecido);
        assert_eq!(risco('H'), Risco::Nenhum); // mas H: é um pendrive: fica fora do PC
    }

    #[test]
    fn descobre_o_disco_fisico_do_windows_deste_pc() {
        assert!(!discos_fisicos(letra_do_windows()).is_empty());
        assert!(discos_fisicos('?').is_empty());
    }
}
