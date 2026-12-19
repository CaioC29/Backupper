//! Backupper: a janela do programa.
//!
//! A tela nunca espera o disco: o trabalho demorado roda em outras threads, que atualizam
//! o `Estado` e pedem para a tela se redesenhar (veja `redesenhar` e `mostrar`).

#![cfg_attr(not(test), windows_subsystem = "windows")] // sem a janela preta de console

mod copia;
mod discos;
mod pastas;

use std::{
    collections::VecDeque,
    path::PathBuf,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

use copia::{Etapa, Fim, Origem, Resultado};
use discos::Disco;
use pastas::Medida;
use slint::{CloseRequestResponse, ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};

slint::include_modules!();

/// De quanto em quanto tempo a tela é atualizada durante os trabalhos longos
const INTERVALO: Duration = Duration::from_millis(150);
/// Quantas falhas cabem na tela (o relatório tem todas)
const MAXIMO_DE_FALHAS: usize = 100;

struct Pasta {
    nome: &'static str,
    caminho: PathBuf,
    medida: Medida,
    pronta: bool,
    marcada: bool,
}

/// O backup em andamento ou recém-terminado
struct Backup {
    /// Posição de cada pasta na lista `Estado::pastas`, e o tamanho dela
    pastas: Vec<(usize, u64)>,
    nome_do_disco: String,
    etapa: Etapa,
    atual: usize,
    bytes_da_pasta: u64,
    arquivo: String,
    /// Medições recentes de (quando, quantos bytes), para calcular a velocidade
    amostras: VecDeque<(Instant, u64)>,
    resultado: Option<Resultado>,
}

#[derive(Default)]
struct Estado {
    pastas: Vec<Pasta>,
    discos: Option<Vec<Disco>>, // None: ainda procurando
    letras: u32,                // discos que existiam na última busca
    destino: Option<char>,
    escolheu_destino: bool, // se foi o usuário, não trocamos por outra sugestão
    backup: Option<Backup>,
}

impl Estado {
    fn disco_de_destino(&self) -> Option<&Disco> {
        self.discos.as_ref()?.iter().find(|d| Some(d.letra) == self.destino)
    }
    fn copiando(&self) -> bool {
        self.backup.as_ref().is_some_and(|b| b.resultado.is_none())
    }
}

type EstadoComum = Arc<Mutex<Estado>>;
type Fraca = slint::Weak<Janela>;

fn main() -> Result<(), slint::PlatformError> {
    let janela = Janela::new()?;
    let comum = EstadoComum::default();
    comum.lock().unwrap().pastas = pastas::do_usuario()
        .into_iter()
        .map(|(nome, caminho)| Pasta { nome, caminho, medida: Medida::default(), pronta: false, marcada: true })
        .collect();

    janela.set_versao(concat!("v", env!("CARGO_PKG_VERSION")).into());
    janela.set_pastas(ModelRc::new(VecModel::<LinhaPasta>::default()));
    janela.set_discos(ModelRc::new(VecModel::<LinhaDisco>::default()));
    janela.set_andamento(ModelRc::new(VecModel::<LinhaAndamento>::default()));
    janela.set_falhas(ModelRc::new(VecModel::<LinhaFalha>::default()));
    mostrar(&janela, &comum.lock().unwrap());

    // Liga cada ação da tela a uma mudança no Estado
    let ao_mudar = |mudar: fn(&mut Estado, usize)| {
        let (fraca, comum) = (janela.as_weak(), comum.clone());
        move |i: i32| {
            let mut estado = comum.lock().unwrap();
            mudar(&mut estado, i as usize);
            mostrar(&fraca.unwrap(), &estado);
        }
    };
    janela.on_alternar_pasta(ao_mudar(|estado, i| {
        if let Some(pasta) = estado.pastas.get_mut(i) {
            pasta.marcada = !pasta.marcada;
        }
    }));
    janela.on_escolher_disco(ao_mudar(|estado, i| {
        estado.destino = estado.discos.as_ref().and_then(|d| d.get(i)).map(|d| d.letra);
        estado.escolheu_destino = true;
    }));

    let parar = Arc::new(AtomicBool::new(false));
    let (fraca, e, p) = (janela.as_weak(), comum.clone(), parar.clone());
    janela.on_comecar(move || comecar(&fraca, &e, &p));
    janela.on_parar(move || parar.store(true, Relaxed));

    let e = comum.clone();
    janela.on_abrir_pasta(move || {
        let estado = e.lock().unwrap();
        if let Some(pasta) = estado.backup.as_ref().and_then(|b| b.resultado.as_ref()?.destino.as_ref()) {
            let _ = Command::new("explorer").arg(pasta).spawn();
        }
    });
    let (fraca, e) = (janela.as_weak(), comum.clone());
    janela.on_voltar(move || {
        e.lock().unwrap().backup = None;
        ler_em_segundo_plano(&fraca, &e); // os tamanhos e o espaço livre mudaram
    });

    // Fechar no meio deixaria o backup pela metade: primeiro é preciso cancelar
    let (fraca, e) = (janela.as_weak(), comum.clone());
    janela.window().on_close_requested(move || {
        if e.lock().unwrap().copiando() {
            fraca.unwrap().set_confirmando(true);
            return CloseRequestResponse::KeepWindowShown;
        }
        CloseRequestResponse::HideWindow
    });

    // Percebe quando um HD externo ou pendrive é ligado ou retirado
    let vigia = Timer::default();
    let (fraca, e) = (janela.as_weak(), comum.clone());
    vigia.start(TimerMode::Repeated, Duration::from_secs(2), move || {
        let mut estado = e.lock().unwrap();
        if estado.backup.is_none() && estado.discos.is_some() && estado.letras != discos::letras() {
            estado.letras = discos::letras();
            let (fraca, e) = (fraca.clone(), e.clone());
            thread::spawn(move || ler_discos(&fraca, &e));
        }
    });

    ler_em_segundo_plano(&janela.as_weak(), &comum);
    janela.run()
}

/// Pede para a tela se redesenhar. Pode ser chamada de qualquer thread.
fn redesenhar(fraca: &Fraca, comum: &EstadoComum) {
    let comum = comum.clone();
    let _ = fraca.upgrade_in_event_loop(move |janela| mostrar(&janela, &comum.lock().unwrap()));
}

// ---------------------------------------------------------------------------
// Trabalhos em segundo plano
// ---------------------------------------------------------------------------
fn ler_em_segundo_plano(fraca: &Fraca, comum: &EstadoComum) {
    {
        let mut estado = comum.lock().unwrap();
        for pasta in &mut estado.pastas {
            (pasta.medida, pasta.pronta) = (Medida::default(), false);
        }
    }
    redesenhar(fraca, comum);
    let (fraca, comum) = (fraca.clone(), comum.clone());
    thread::spawn(move || {
        ler_discos(&fraca, &comum);
        medir_pastas(&fraca, &comum);
    });
}

fn ler_discos(fraca: &Fraca, comum: &EstadoComum) {
    let letras = discos::letras();
    let discos = discos::listar(); // pode demorar, se um HD precisar "acordar"
    {
        let mut estado = comum.lock().unwrap();
        let destino_sumiu = !discos.iter().any(|d| Some(d.letra) == estado.destino);
        if destino_sumiu || !estado.escolheu_destino {
            estado.destino = discos::sugerir(&discos);
            estado.escolheu_destino = false;
        }
        estado.discos = Some(discos);
        estado.letras = letras;
    }
    redesenhar(fraca, comum);
}

/// Mede uma pasta por vez de propósito: num HD antigo, ler várias ao mesmo tempo é mais
/// lento, porque a agulha fica pulando de um lado para o outro.
fn medir_pastas(fraca: &Fraca, comum: &EstadoComum) {
    let caminhos: Vec<PathBuf> = comum.lock().unwrap().pastas.iter().map(|p| p.caminho.clone()).collect();
    for (i, caminho) in caminhos.iter().enumerate() {
        let mut ultimo = Instant::now();
        let medida = pastas::medir(caminho, |parcial| {
            if ultimo.elapsed() > INTERVALO {
                ultimo = Instant::now();
                comum.lock().unwrap().pastas[i].medida = parcial;
                redesenhar(fraca, comum);
            }
        });
        {
            let pasta = &mut comum.lock().unwrap().pastas[i];
            (pasta.medida, pasta.pronta) = (medida, true);
        }
        redesenhar(fraca, comum);
    }
}

fn comecar(fraca: &Fraca, comum: &EstadoComum, parar: &Arc<AtomicBool>) {
    let mut estado = comum.lock().unwrap();
    let Some(disco) = estado.disco_de_destino() else { return };
    if estado.backup.is_some() {
        return;
    }
    let fat32 = disco.fat32;
    let raiz = match pastas::pasta_de_teste() {
        Some(teste) => teste.join("destino"),
        None => PathBuf::from(format!("{}:\\", disco.letra)),
    };
    let marcadas = || estado.pastas.iter().enumerate().filter(|(_, p)| p.marcada);
    let origens: Vec<Origem> =
        marcadas().map(|(_, p)| Origem { nome: p.nome, caminho: p.caminho.clone() }).collect();
    estado.backup = Some(Backup {
        pastas: marcadas().map(|(i, p)| (i, p.medida.bytes)).collect(),
        nome_do_disco: format!("{} ({}:)", disco.nome, disco.letra),
        etapa: Etapa::Copiando,
        atual: 0,
        bytes_da_pasta: 0,
        arquivo: String::new(),
        amostras: VecDeque::new(),
        resultado: None,
    });
    parar.store(false, Relaxed);
    let janela = fraca.unwrap();
    janela.set_confirmando(false);
    mostrar(&janela, &estado);
    drop(estado);

    let (fraca, comum, parar) = (fraca.clone(), comum.clone(), parar.clone());
    thread::spawn(move || {
        let mut ultimo = Instant::now() - INTERVALO;
        let resultado = copia::fazer_backup(&origens, &raiz, fat32, &parar, |andamento| {
            if cfg!(feature = "teste") {
                thread::sleep(Duration::from_millis(60));
            }
            if ultimo.elapsed() < INTERVALO {
                return;
            }
            ultimo = Instant::now();
            if let Some(backup) = &mut comum.lock().unwrap().backup {
                backup.anotar(andamento);
            }
            redesenhar(&fraca, &comum);
        });
        if let Some(backup) = &mut comum.lock().unwrap().backup {
            backup.resultado = Some(resultado);
        }
        redesenhar(&fraca, &comum);
    });
}

impl Backup {
    fn anotar(&mut self, andamento: copia::Andamento) {
        if self.etapa != andamento.etapa {
            self.amostras.clear(); // ler e gravar têm velocidades diferentes
        }
        self.etapa = andamento.etapa;
        self.atual = andamento.pasta;
        self.bytes_da_pasta = andamento.bytes_da_pasta;
        self.arquivo = andamento.arquivo.file_name().unwrap_or_default().to_string_lossy().into();
        self.amostras.push_back((Instant::now(), self.feitos()));
        while self.amostras.front().is_some_and(|(quando, _)| quando.elapsed() > Duration::from_secs(20)) {
            self.amostras.pop_front();
        }
    }

    fn total(&self) -> u64 {
        self.pastas.iter().map(|(_, bytes)| bytes).sum()
    }

    fn feitos(&self) -> u64 {
        let anteriores: u64 = self.pastas[..self.atual].iter().map(|(_, bytes)| bytes).sum();
        anteriores + self.bytes_da_pasta.min(self.pastas[self.atual].1)
    }

    /// Bytes por segundo nos últimos 20 segundos. None enquanto é cedo para saber.
    fn velocidade(&self) -> Option<f64> {
        let ((t0, b0), (t1, b1)) = (self.amostras.front()?, self.amostras.back()?);
        let segundos = t1.duration_since(*t0).as_secs_f64();
        (segundos > 2.0 && b1 > b0).then(|| (b1 - b0) as f64 / segundos)
    }
}

// ---------------------------------------------------------------------------
// Do Estado para a tela
// ---------------------------------------------------------------------------
fn mostrar(janela: &Janela, estado: &Estado) {
    let fase = match &estado.backup {
        None => Fase::Escolha,
        Some(Backup { resultado: Some(_), .. }) => Fase::Fim,
        Some(Backup { etapa: Etapa::Copiando, .. }) => Fase::Copiando,
        Some(Backup { etapa: Etapa::Conferindo, .. }) => Fase::Conferindo,
    };
    if fase != janela.get_fase() {
        janela.set_confirmando(false);
        janela.set_parando(false);
        janela.set_fase(fase);
    }
    match &estado.backup {
        None => mostrar_escolha(janela, estado),
        Some(backup) => match &backup.resultado {
            None => mostrar_andamento(janela, estado, backup),
            Some(resultado) => mostrar_resultado(janela, estado, resultado),
        },
    }
}

fn mostrar_escolha(janela: &Janela, estado: &Estado) {
    let linhas = estado.pastas.iter().enumerate().map(|(i, p)| LinhaPasta {
        icone: i as i32,
        nome: p.nome.into(),
        detalhe: match p.medida.falhas {
            0 => p.caminho.display().to_string(),
            n => quantos(n as u64, "item não pôde ser lido", "itens não puderam ser lidos"),
        }
        .into(),
        alerta: p.medida.falhas > 0,
        tamanho: if p.pronta || p.medida.bytes > 0 { tamanho(p.medida.bytes) } else { "…".into() }.into(),
        pronta: p.pronta,
        marcada: p.marcada,
    });
    atualizar(&janela.get_pastas(), linhas.collect());

    let linhas = estado.discos.iter().flatten().map(|d| LinhaDisco {
        nome: format!("{} ({}:)", d.nome, d.letra).into(),
        detalhe: if d.do_sistema {
            "É o disco do Windows: o backup some se você formatar".into()
        } else {
            format!("{} livres de {}", tamanho(d.livre), tamanho(d.total)).into()
        },
        alerta: d.do_sistema,
        escolhido: estado.destino == Some(d.letra),
    });
    atualizar(&janela.get_discos(), linhas.collect());
    janela.set_procurando_discos(estado.discos.is_none());

    let marcadas: Vec<&Pasta> = estado.pastas.iter().filter(|p| p.marcada).collect();
    let total: u64 = marcadas.iter().map(|p| p.medida.bytes).sum();
    let maior = marcadas.iter().map(|p| p.medida.maior).max().unwrap_or(0);
    let contando = marcadas.iter().any(|p| !p.pronta);

    let mut alerta = false;
    let mut pode_comecar = false;
    let aviso = match estado.disco_de_destino() {
        _ if marcadas.is_empty() => "Marque pelo menos uma para continuar".to_string(),
        None if estado.discos.is_none() => "Procurando discos…".into(),
        None => "Conecte um HD externo ou pendrive".into(),
        Some(d) if total > d.livre => {
            alerta = true;
            format!("Não cabe em {}: faltam {}", d.letra, tamanho(total - d.livre))
        }
        Some(_) if contando => "Calculando o tamanho…".into(),
        Some(d) => {
            pode_comecar = true;
            alerta = d.fat32 && maior > copia::LIMITE_FAT32;
            if alerta {
                format!("{}: usa FAT32, e arquivos de mais de 4 GB ficarão de fora", d.letra)
            } else {
                format!("Cabe em {}:, com {} de sobra", d.letra, tamanho(d.livre - total))
            }
        }
    };
    janela.set_resumo(if marcadas.is_empty() {
        "Nenhuma pasta marcada".into()
    } else {
        format!("{}, {}", quantos(marcadas.len() as u64, "pasta", "pastas"), tamanho(total)).into()
    });
    janela.set_aviso(aviso.into());
    janela.set_aviso_alerta(alerta);
    janela.set_pode_comecar(pode_comecar);
}

fn mostrar_andamento(janela: &Janela, estado: &Estado, backup: &Backup) {
    let copiando = backup.etapa == Etapa::Copiando;
    let (total, feitos) = (backup.total(), backup.feitos());
    let nome = estado.pastas[backup.pastas[backup.atual].0].nome;

    let mut detalhe = format!("{} de {}", tamanho(feitos), tamanho(total));
    if let Some(velocidade) = backup.velocidade() {
        let falta = total.saturating_sub(feitos) as f64 / velocidade;
        detalhe += &format!(", a {}/s. {}", tamanho(velocidade as u64), tempo_restante(falta));
    }
    janela.set_titulo(format!("{} {nome}", if copiando { "Copiando" } else { "Conferindo" }).into());
    janela.set_fracao(if total == 0 { 0.0 } else { (feitos as f64 / total as f64) as f32 });
    janela.set_detalhe(detalhe.into());
    janela.set_arquivo(backup.arquivo.as_str().into());

    let linhas = backup.pastas.iter().enumerate().map(|(i, (pasta, bytes))| LinhaAndamento {
        icone: *pasta as i32,
        nome: estado.pastas[*pasta].nome.into(),
        situacao: if i == backup.atual {
            let parte = backup.bytes_da_pasta.min(*bytes) as f64 / (*bytes).max(1) as f64;
            format!("{:.0}%", (parte * 100.0).floor())
        } else {
            match (i < backup.atual, copiando) {
                (true, true) => "Copiada",
                (true, false) => "Conferida",
                (false, true) => "Na fila",
                (false, false) => "Copiada",
            }
            .into()
        }
        .into(),
        feita: i < backup.atual,
        atual: i == backup.atual,
    });
    atualizar(&janela.get_andamento(), linhas.collect());

    janela.set_resumo(format!("Salvando em {}", backup.nome_do_disco).into());
    janela.set_aviso(if copiando {
        "Etapa 1 de 2. Você pode continuar usando o PC".into()
    } else {
        "Etapa 2 de 2. Comparando a cópia com o original".into()
    });
    janela.set_aviso_alerta(false);
}

fn mostrar_resultado(janela: &Janela, estado: &Estado, r: &Resultado) {
    let falhas = r.falhas.len();
    let copiados = format!("{} ({})", quantos(r.arquivos, "arquivo", "arquivos"), tamanho(r.bytes));
    let (titulo, mut texto) = match &r.fim {
        Fim::Conferido if falhas == 0 => ("Backup concluído".into(), format!("{copiados}, tudo copiado e conferido.")),
        Fim::Conferido => (
            format!("Backup concluído, com {}", quantos(falhas as u64, "falha", "falhas")),
            format!("{copiados} salvos. Veja o que falhou antes de formatar o PC."),
        ),
        Fim::SemConferir => (
            "Backup concluído, sem conferir".into(),
            format!("{copiados} salvos, mas a conferência foi pulada."),
        ),
        Fim::Cancelado => ("Backup cancelado".into(), format!("{copiados} já tinham sido copiados. Faltam os outros.")),
        Fim::Interrompido(motivo) => (motivo.clone(), format!("O backup ficou incompleto: só {copiados} foram salvos.")),
    };
    if r.na_nuvem > 0 {
        texto += &format!(
            " {} só no OneDrive, que continuam na nuvem e não foram copiados.",
            quantos(r.na_nuvem, "arquivo está", "arquivos estão")
        );
    }
    if r.fim == Fim::Conferido && estado.disco_de_destino().is_some_and(|d| d.removivel) {
        texto += " Antes de tirar o pendrive, use “Remover hardware com segurança”.";
    }
    janela.set_titulo(titulo.into());
    janela.set_detalhe(texto.into());
    janela.set_sucesso(r.fim == Fim::Conferido && falhas == 0);

    let linhas = r.falhas.iter().take(MAXIMO_DE_FALHAS).map(|f| LinhaFalha {
        nome: f.caminho.file_name().unwrap_or(f.caminho.as_os_str()).to_string_lossy().as_ref().into(),
        motivo: match f.caminho.parent() {
            Some(pasta) => format!("{}, em {}", f.motivo, pasta.display()),
            None => f.motivo.clone(),
        }
        .into(),
    });
    atualizar(&janela.get_falhas(), linhas.collect());
    janela.set_mais_falhas(if falhas > MAXIMO_DE_FALHAS {
        format!("E mais {}, no relatório dentro da pasta", falhas - MAXIMO_DE_FALHAS).into()
    } else {
        Default::default()
    });

    let nome = r.destino.as_ref().and_then(|d| d.file_name()).unwrap_or_default();
    janela.set_tem_pasta(r.destino.is_some());
    janela.set_resumo(if r.destino.is_some() { "Pasta do backup" } else { "Nada foi salvo" }.into());
    janela.set_aviso(nome.to_string_lossy().as_ref().into());
    janela.set_aviso_alerta(false);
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

// ---------------------------------------------------------------------------
// Textos
// ---------------------------------------------------------------------------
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

/// (29168, "arquivo", "arquivos") -> "29.168 arquivos"
fn quantos(n: u64, um: &str, varios: &str) -> String {
    let digitos = n.to_string();
    let mut numero = String::new();
    for (i, digito) in digitos.chars().enumerate() {
        if i > 0 && (digitos.len() - i) % 3 == 0 {
            numero.push('.');
        }
        numero.push(digito);
    }
    format!("{numero} {}", if n == 1 { um } else { varios })
}

fn tempo_restante(segundos: f64) -> String {
    let minutos = (segundos / 60.0).ceil() as u64;
    match minutos {
        0 | 1 => "Falta menos de 1 min".into(),
        2..60 => format!("Faltam cerca de {minutos} min"),
        _ => format!("Faltam cerca de {} h {:02} min", minutos / 60, minutos % 60),
    }
}
