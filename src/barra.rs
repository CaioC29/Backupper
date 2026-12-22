//! O andamento no ícone da barra de tarefas, para acompanhar com a janela minimizada.

use std::{cell::Cell, ffi::c_void, ptr};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::{
    Win32::{
        Foundation::HWND,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{GUID, HRESULT},
};

use crate::copia::{Etapa, Fim, Resultado};

#[derive(Debug, PartialEq)]
pub enum Sinal {
    Nada,
    /// Quanto já foi feito, de 0 a 1
    Andando(f64),
    /// Terminou, mas com falhas
    Atencao,
    /// Parou no meio
    Erro,
}

/// A cópia enche a primeira metade da barra, e a conferência, a segunda. Se cada etapa
/// enchesse a barra toda, pareceria que o backup acabou antes da conferência.
pub fn andamento(etapa: Etapa, feitos: u64, total: u64) -> Sinal {
    let parte = (feitos as f64 / total.max(1) as f64).min(1.0) / 2.0;
    Sinal::Andando(match etapa {
        Etapa::Copiando => parte,
        Etapa::Conferindo => (0.5 + parte).min(0.99), // cheia, só quando terminar
    })
}

pub fn do_fim(resultado: &Resultado) -> Sinal {
    match resultado.fim {
        Fim::Desconectado(_) | Fim::Interrompido(_) => Sinal::Erro,
        Fim::Cancelado => Sinal::Nada, // foi o próprio usuário que parou
        Fim::Conferido | Fim::SemConferir if resultado.falhas.is_empty() => Sinal::Nada,
        Fim::Conferido | Fim::SemConferir => Sinal::Atencao,
    }
}

/// O começo da ITaskbarList3, a parte do Windows que desenha no ícone. A ordem das funções
/// é a do Windows e não pode mudar; as que não usamos ficam em `_outras` e `_mais`.
#[repr(C)]
struct Funcoes {
    _outras: [usize; 3],
    iniciar: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    _mais: [usize; 5],
    progresso: unsafe extern "system" fn(*mut c_void, HWND, u64, u64) -> HRESULT,
    estado: unsafe extern "system" fn(*mut c_void, HWND, TBPFLAG) -> HRESULT,
}
const ITASKBARLIST3: GUID = GUID::from_u128(0xea1afb91_9e28_4b86_90e9_9e9f8a5eefaf);

thread_local! {
    /// Criada no primeiro uso e mantida até o programa fechar. Nula se o Windows recusar:
    /// aí o ícone só fica sem a barra
    static LISTA: *mut c_void = {
        let mut lista = ptr::null_mut();
        unsafe {
            CoCreateInstance(&TaskbarList, ptr::null_mut(), CLSCTX_INPROC_SERVER, &ITASKBARLIST3, &mut lista);
            if !lista.is_null() && (funcoes(lista).iniciar)(lista) < 0 {
                lista = ptr::null_mut();
            }
        }
        lista
    };
    /// Se o ícone mostra como o backup terminou, até o usuário voltar à janela
    static ESPERANDO: Cell<bool> = const { Cell::new(false) };
}

/// Um objeto do Windows começa pelo endereço da lista de funções dele.
unsafe fn funcoes<'a>(lista: *mut c_void) -> &'a Funcoes {
    unsafe { &**(lista as *const *const Funcoes) }
}

/// Só pode ser chamada da thread da janela, como as outras duas abaixo.
pub fn mostrar(janela: &slint::Window, sinal: Sinal) {
    let Some(hwnd) = hwnd(janela) else { return };
    let lista = LISTA.with(|lista| *lista);
    if lista.is_null() {
        return;
    }
    let (estado, parte) = match sinal {
        Sinal::Nada => (TBPF_NOPROGRESS, None),
        Sinal::Andando(parte) => (TBPF_NORMAL, Some(parte)),
        Sinal::Atencao => (TBPF_PAUSED, Some(1.0)), // amarela
        Sinal::Erro => (TBPF_ERROR, Some(1.0)),     // vermelha
    };
    unsafe {
        let funcoes = funcoes(lista);
        if let Some(parte) = parte {
            (funcoes.progresso)(lista, hwnd, (parte * 1000.0) as u64, 1000);
        }
        (funcoes.estado)(lista, hwnd, estado);
    }
}

/// O backup acabou. Se o usuário estiver em outra janela, chama a atenção dele.
pub fn terminou(janela: &slint::Window, sinal: Sinal) {
    let Some(hwnd) = hwnd(janela) else { return };
    if unsafe { GetForegroundWindow() } == hwnd {
        return mostrar(janela, Sinal::Nada);
    }
    mostrar(janela, sinal);
    ESPERANDO.set(true);
    let piscar = FLASHWINFO {
        cbSize: size_of::<FLASHWINFO>() as u32, hwnd, dwFlags: FLASHW_TRAY, uCount: 4, dwTimeout: 0,
    };
    unsafe { FlashWindowEx(&piscar) };
}

/// Limpa o ícone quando o usuário volta à janela e vê como terminou.
pub fn limpar_se_viu(janela: &slint::Window) {
    if ESPERANDO.get() && hwnd(janela) == Some(unsafe { GetForegroundWindow() }) {
        ESPERANDO.set(false);
        mostrar(janela, Sinal::Nada);
    }
}

fn hwnd(janela: &slint::Window) -> Option<HWND> {
    match janela.window_handle().window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get() as HWND),
        _ => None,
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::copia::{Falha, Lista};

    #[test]
    fn as_duas_etapas_dividem_a_mesma_barra() {
        assert_eq!(andamento(Etapa::Copiando, 0, 200), Sinal::Andando(0.0));
        assert_eq!(andamento(Etapa::Copiando, 100, 200), Sinal::Andando(0.25));
        assert_eq!(andamento(Etapa::Copiando, 200, 200), Sinal::Andando(0.5));
        assert_eq!(andamento(Etapa::Conferindo, 100, 200), Sinal::Andando(0.75));
        assert_eq!(andamento(Etapa::Conferindo, 0, 0), Sinal::Andando(0.5)); // só arquivos vazios
    }

    #[test]
    fn a_barra_nunca_fica_cheia_antes_do_fim() {
        // Cheia, pareceria que já dá para tirar o pendrive
        assert_eq!(andamento(Etapa::Conferindo, 200, 200), Sinal::Andando(0.99));
        assert_eq!(andamento(Etapa::Copiando, 900, 200), Sinal::Andando(0.5));
    }

    #[test]
    fn o_fim_mostra_se_algo_deu_errado() {
        let fim = |fim, falhas: usize| {
            let falha = |_| Falha { caminho: "a.txt".into(), motivo: "está aberto".into() };
            do_fim(&Resultado {
                destino: None, arquivos: 0, bytes: 0, na_nuvem: vec![], atalhos: vec![], lista: Lista::NaoPedida,
                falhas: (0..falhas).map(falha).collect(), fim,
            })
        };
        assert_eq!(fim(Fim::Conferido, 0), Sinal::Nada);
        assert_eq!(fim(Fim::Conferido, 1), Sinal::Atencao);
        assert_eq!(fim(Fim::SemConferir, 1), Sinal::Atencao);
        assert_eq!(fim(Fim::Cancelado, 0), Sinal::Nada);
        assert_eq!(fim(Fim::Desconectado(Etapa::Conferindo), 0), Sinal::Erro);
        assert_eq!(fim(Fim::Interrompido("O disco encheu".into()), 1), Sinal::Erro);
    }
}
