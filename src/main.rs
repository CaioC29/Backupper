//! Backupper: a janela do programa.
//!
//! A tela nunca espera o disco: discos e tamanhos são lidos em outra thread, que
//! atualiza o `Estado` e pede para a tela se redesenhar.
//!
//! VERSÃO DE TESTE: só mostra as pastas e os discos. Ainda não copia nada.

#![windows_subsystem = "windows"] // sem a janela preta de console

mod discos;
mod pastas;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use discos::Disco;
use pastas::Medida;
use slint::{ComponentHandle, Model, ModelRc, VecModel};

slint::include_modules!();

struct Pasta {
    nome: &'static str,
    caminho: PathBuf,
    medida: Medida,
    pronta: bool,
    marcada: bool,
}

#[derive(Default)]
struct Estado {
    pastas: Vec<Pasta>,
    discos: Option<Vec<Disco>>, // None: ainda procurando
    destino: Option<usize>,
}

type EstadoComum = Arc<Mutex<Estado>>;

fn main() -> Result<(), slint::PlatformError> {
    let janela = Janela::new()?;
    let estado = EstadoComum::default();
    estado.lock().unwrap().pastas = pastas::do_usuario()
        .into_iter()
        .map(|(nome, caminho)| Pasta { nome, caminho, medida: Medida::default(), pronta: false, marcada: true })
        .collect();

    janela.set_pastas(ModelRc::new(VecModel::<LinhaPasta>::default()));
    janela.set_discos(ModelRc::new(VecModel::<LinhaDisco>::default()));
    mostrar(&janela, &estado.lock().unwrap());

    let (fraca, comum) = (janela.as_weak(), estado.clone());
    janela.on_alternar_pasta(move |i| {
        let mut estado = comum.lock().unwrap();
        if let Some(pasta) = estado.pastas.get_mut(i as usize) {
            pasta.marcada = !pasta.marcada;
        }
        mostrar(&fraca.unwrap(), &estado);
    });

    let (fraca, comum) = (janela.as_weak(), estado.clone());
    janela.on_escolher_disco(move |i| {
        let mut estado = comum.lock().unwrap();
        estado.destino = Some(i as usize);
        mostrar(&fraca.unwrap(), &estado);
    });

    let fraca = janela.as_weak();
    thread::spawn(move || ler_tudo(fraca, estado));
    janela.run()
}

/// Roda fora da tela. Lê uma pasta por vez de propósito: num HD antigo, ler várias ao
/// mesmo tempo é mais lento, porque a agulha fica pulando de um lado para o outro.
fn ler_tudo(janela: slint::Weak<Janela>, comum: EstadoComum) {
    let redesenhar = || {
        let comum = comum.clone();
        let _ = janela.upgrade_in_event_loop(move |janela| mostrar(&janela, &comum.lock().unwrap()));
    };

    let discos = discos::listar();
    {
        let mut estado = comum.lock().unwrap();
        estado.destino = discos::sugerir(&discos);
        estado.discos = Some(discos);
    }
    redesenhar();

    let caminhos: Vec<PathBuf> = comum.lock().unwrap().pastas.iter().map(|p| p.caminho.clone()).collect();
    for (i, caminho) in caminhos.iter().enumerate() {
        let mut ultimo = Instant::now();
        let medida = pastas::medir(caminho, |parcial| {
            if ultimo.elapsed() > Duration::from_millis(100) {
                ultimo = Instant::now();
                comum.lock().unwrap().pastas[i].medida = parcial;
                redesenhar();
            }
        });
        {
            let mut estado = comum.lock().unwrap();
            estado.pastas[i].medida = medida;
            estado.pastas[i].pronta = true;
        }
        redesenhar();
    }
}

/// Passa o `Estado` para a tela.
fn mostrar(janela: &Janela, estado: &Estado) {
    let linhas = estado.pastas.iter().enumerate().map(|(i, p)| LinhaPasta {
        icone: i as i32,
        nome: p.nome.into(),
        detalhe: match p.medida.falhas {
            0 => p.caminho.display().to_string(),
            1 => "1 item não pôde ser lido".into(),
            n => format!("{n} itens não puderam ser lidos"),
        }
        .into(),
        alerta: p.medida.falhas > 0,
        tamanho: if p.pronta || p.medida.bytes > 0 { tamanho(p.medida.bytes) } else { "…".into() }.into(),
        pronta: p.pronta,
        marcada: p.marcada,
    });
    atualizar(&janela.get_pastas(), linhas.collect());

    let discos = estado.discos.as_deref().unwrap_or_default();
    let linhas = discos.iter().enumerate().map(|(i, d)| LinhaDisco {
        nome: format!("{} ({}:)", d.nome, d.letra).into(),
        detalhe: if d.do_sistema {
            "É o disco do Windows: o backup some se você formatar".into()
        } else {
            format!("{} livres de {}", tamanho(d.livre), tamanho(d.total)).into()
        },
        alerta: d.do_sistema,
        escolhido: estado.destino == Some(i),
    });
    atualizar(&janela.get_discos(), linhas.collect());
    janela.set_procurando_discos(estado.discos.is_none());

    let marcadas: Vec<&Pasta> = estado.pastas.iter().filter(|p| p.marcada).collect();
    let total: u64 = marcadas.iter().map(|p| p.medida.bytes).sum();
    let contando = marcadas.iter().any(|p| !p.pronta);
    let destino = estado.destino.and_then(|i| discos.get(i));
    let falta = destino.map_or(0, |d| total.saturating_sub(d.livre));

    let (resumo, aviso) = match marcadas.len() {
        0 => ("Nenhuma pasta marcada".into(), "Marque pelo menos uma para continuar".to_string()),
        n => (
            format!("{n} {}, {}", if n == 1 { "pasta" } else { "pastas" }, tamanho(total)),
            match destino {
                _ if falta > 0 => format!("Não cabe no disco escolhido: faltam {}", tamanho(falta)),
                _ if contando => "Calculando o tamanho…".into(),
                Some(d) => format!("Cabe em {}:, com {} de sobra", d.letra, tamanho(d.livre - total)),
                None if estado.discos.is_none() => "Procurando discos…".into(),
                None => "Conecte um HD externo ou pendrive".into(),
            },
        ),
    };
    janela.set_resumo(resumo.into());
    janela.set_aviso(aviso.into());
    janela.set_nao_cabe(falta > 0);
    janela.set_pode_comecar(!marcadas.is_empty() && !contando && destino.is_some() && falta == 0);
}

/// Troca só as linhas que mudaram, para não perder o foco do teclado nem piscar.
fn atualizar<T: Clone + PartialEq + 'static>(modelo: &ModelRc<T>, linhas: Vec<T>) {
    let modelo = modelo.as_any().downcast_ref::<VecModel<T>>().unwrap();
    if modelo.row_count() != linhas.len() {
        modelo.set_vec(linhas);
        return;
    }
    for (i, linha) in linhas.into_iter().enumerate() {
        if modelo.row_data(i).as_ref() != Some(&linha) {
            modelo.set_row_data(i, linha);
        }
    }
}

/// 1536 -> "1,5 KB" (com vírgula, e contando de 1024 em 1024 como o Explorer)
fn tamanho(bytes: u64) -> String {
    let mut valor = bytes as f64;
    let mut unidade = "bytes";
    for proxima in ["KB", "MB", "GB", "TB"] {
        if valor < 1024.0 {
            break;
        }
        valor /= 1024.0;
        unidade = proxima;
    }
    let casas = if unidade == "bytes" || valor >= 100.0 { 0 } else { 1 };
    format!("{valor:.casas$} {unidade}").replace('.', ",")
}
