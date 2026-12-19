//! Roda antes de cada compilação: prepara a tela e o ícone do .exe.

use std::{env, fs, path::Path};

use resvg::{tiny_skia::{Pixmap, Transform}, usvg};

fn main() {
    slint_build::compile("ui/janela.slint").unwrap();

    println!("cargo:rerun-if-changed=assets");
    let ico = Path::new(&env::var("OUT_DIR").unwrap()).join("icone.ico");
    fs::write(&ico, montar_ico()).unwrap();
    winresource::WindowsResource::new()
        .set_icon(ico.to_str().unwrap())
        .set("ProductName", "Backupper")
        .set("FileDescription", "Backupper")
        .compile()
        .unwrap();
}

/// Um .ico é um índice seguido das imagens: aqui, um PNG para cada tamanho.
fn montar_ico() -> Vec<u8> {
    const TAMANHOS: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];
    let imagens = TAMANHOS.map(|t| {
        desenhar(if t <= 48 { "assets/icone-pequeno.svg" } else { "assets/icone.svg" }, t)
    });

    let mut ico = vec![0, 0, 1, 0, TAMANHOS.len() as u8, 0];
    let mut posicao = 6 + 16 * TAMANHOS.len() as u32;
    for (tamanho, png) in TAMANHOS.iter().zip(&imagens) {
        let lado = *tamanho as u8; // 256 vira 0, que é como o formato representa 256
        ico.extend([lado, lado, 0, 0, 1, 0, 32, 0]);
        ico.extend((png.len() as u32).to_le_bytes());
        ico.extend(posicao.to_le_bytes());
        posicao += png.len() as u32;
    }
    ico.extend(imagens.concat());
    ico
}

fn desenhar(svg: &str, tamanho: u32) -> Vec<u8> {
    let desenho = usvg::Tree::from_data(&fs::read(svg).unwrap(), &usvg::Options::default()).unwrap();
    let escala = tamanho as f32 / desenho.size().width();
    let mut imagem = Pixmap::new(tamanho, tamanho).unwrap();
    resvg::render(&desenho, Transform::from_scale(escala, escala), &mut imagem.as_mut());
    imagem.encode_png().unwrap()
}
