//! The built-in recognizer of handwritten formulas, which runs the InkTeX model on the CPU.
//!
//! Rnote starts itself with [`ARGUMENT`] for it, as an own process like any other recognizer
//! program, see [`crate::recognition`].

mod preprocess;

use crate::models::ModelId;
use anyhow::{Context as _, ensure};
use ort::environment::Environment;
use ort::memory::Allocator;
use ort::session::{Session, SessionInputValue, SessionOutputs};
use ort::value::{DynValue, Tensor};
use preprocess::Point;
use serde::Deserialize;
use std::borrow::Cow;
use std::io::{BufRead, Write};
use std::path::Path;

pub const ARGUMENT: &str = "--recognize-formulas";

const START: i64 = 1;
const END: i64 = 3;
const MAX_TOKENS: i64 = 255;
const LAYERS: usize = 6;
const HEADS: usize = 8;
const HEAD_SIZE: usize = 64;
const STYLE_SIZE: usize = 64;

const THREADS: usize = 4;

/// Answers the requests on the standard input until it is closed.
pub fn serve() -> anyhow::Result<()> {
    let folder = ModelId::Formula
        .folder()
        .context("no folder for application data")?;
    let mut recognizer = Recognizer::load(&folder)?;
    for line in std::io::stdin().lock().lines() {
        let latex = serde_json::from_str(&line?)
            .map_err(anyhow::Error::from)
            .and_then(|request| recognizer.recognize(request));
        let answer = match latex {
            Ok(latex) => serde_json::json!({ "latex": latex }),
            Err(e) => serde_json::json!({ "error": format!("{e:#}") }),
        };
        let mut output = std::io::stdout().lock();
        writeln!(output, "{answer}")?;
        output.flush()?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct Request {
    strokes: Vec<Vec<Point>>,
}

#[derive(Deserialize)]
struct Manifest {
    tokenizer: Tokenizer,
}

#[derive(Deserialize)]
struct Tokenizer {
    tokens: Vec<String>,
}

impl Tokenizer {
    fn latex(&self, tokens: &[i64]) -> String {
        let mut latex = String::new();
        let mut after_command = false;
        for token in tokens.iter().map(|&t| &self.tokens[t as usize]) {
            if after_command && token.starts_with(|c: char| c.is_ascii_alphabetic()) {
                latex.push(' ');
            }
            latex.push_str(token);
            after_command =
                token.starts_with('\\') && token.ends_with(|c: char| c.is_ascii_alphabetic());
        }
        latex
    }
}

/// Named inputs for the decoder.
type Inputs = Vec<(String, DynValue)>;

fn layer_names(prefix: &str) -> impl Iterator<Item = String> {
    (0..LAYERS).map(move |layer| format!("{prefix}_{layer}"))
}

fn take(outputs: &mut SessionOutputs<'_>, name: String) -> anyhow::Result<(String, DynValue)> {
    let value = outputs
        .remove(&name)
        .with_context(|| format!("the model has no output {name}"))?;
    Ok((name, value))
}

/// What the decoder remembers of no tokens yet.
fn empty_memory() -> anyhow::Result<Inputs> {
    layer_names("past_k")
        .chain(layer_names("past_v"))
        .map(|name| {
            let value = Tensor::<f32>::new(&Allocator::default(), [1, HEADS, 0, HEAD_SIZE])?;
            Ok((name, value.into_dyn()))
        })
        .collect()
}

struct Recognizer {
    encoder: Session,
    decoder: Session,
    tokenizer: Tokenizer,
}

impl Recognizer {
    fn load(folder: &Path) -> anyhow::Result<Self> {
        let manifest = std::fs::read_to_string(folder.join("manifest.json"))?;
        let manifest: Manifest = serde_json::from_str(&manifest)?;
        let environment = ort::init().build()?;
        Ok(Self {
            encoder: session(&environment, &folder.join("encoder_int8.onnx"))?,
            decoder: session(&environment, &folder.join("decoder_step_int8.onnx"))?,
            tokenizer: manifest.tokenizer,
        })
    }

    fn recognize(&mut self, request: Request) -> anyhow::Result<String> {
        let mut strokes = request.strokes;
        strokes.retain(|stroke| !stroke.is_empty());
        ensure!(!strokes.is_empty(), "no strokes");
        let ink = self.encode(&strokes)?;
        let tokens = self.decode(&ink)?;
        Ok(self.tokenizer.latex(&tokens))
    }

    /// What the decoder is to know of the strokes.
    fn encode(&mut self, strokes: &[Vec<Point>]) -> anyhow::Result<Inputs> {
        let chunks = preprocess::chunks(strokes);
        let strip = preprocess::strip(strokes);
        let n = chunks.count;
        let mut outputs = self.encoder.run(ort::inputs![
            "images" => Tensor::from_array(([1, 2, preprocess::HEIGHT, strip.width], strip.pixels))?,
            "image_widths" => Tensor::from_array(([1], vec![strip.content_width as i64]))?,
            "chunk_points" => Tensor::from_array(([1, n, preprocess::CHUNK, preprocess::FEATURES], chunks.points))?,
            "chunk_point_mask" => Tensor::from_array(([1, n, preprocess::CHUNK], chunks.point_mask))?,
            "chunk_meta" => Tensor::from_array(([1, n, preprocess::META], chunks.meta))?,
            "chunk_mask" => Tensor::from_array(([1, n], chunks.mask))?,
            "writer_style" => Tensor::from_array(([1, STYLE_SIZE], vec![0f32; STYLE_SIZE]))?,
        ])?;
        layer_names("cross_k")
            .chain(layer_names("cross_v"))
            .chain(["memory_mask".to_owned()])
            .map(|name| take(&mut outputs, name))
            .collect()
    }

    /// Reads the ink token by token, always taking the most probable one.
    fn decode(&mut self, ink: &Inputs) -> anyhow::Result<Vec<i64>> {
        let mut tokens = Vec::new();
        let mut last = START;
        let mut memory = empty_memory()?;
        for position in 0..MAX_TOKENS {
            let mut inputs: Vec<(Cow<'_, str>, SessionInputValue<'_>)> = vec![
                (
                    "token_ids".into(),
                    Tensor::from_array(([1, 1], vec![last]))?.into(),
                ),
                (
                    "position".into(),
                    Tensor::from_array(([1], vec![position]))?.into(),
                ),
            ];
            let known = memory.iter().chain(ink);
            inputs.extend(known.map(|(name, value)| (name.as_str().into(), value.into())));
            let mut outputs = self.decoder.run(inputs)?;
            let (_, logits) = outputs["logits"].try_extract_tensor::<f32>()?;
            last = (END..)
                .zip(&logits[END as usize..])
                .max_by(|(_, a), (_, b)| a.total_cmp(b))
                .map_or(END, |(token, _)| token);
            if last == END {
                break;
            }
            tokens.push(last);
            let grown = memory
                .iter()
                .map(|(name, _)| {
                    let (_, value) = take(&mut outputs, name.replace("past", "new"))?;
                    Ok((name.clone(), value))
                })
                .collect::<anyhow::Result<_>>()?;
            drop(outputs);
            memory = grown;
        }
        Ok(tokens)
    }
}

fn session(environment: &Environment, file: &Path) -> anyhow::Result<Session> {
    Ok(Session::builder(environment)?
        .with_intra_threads(THREADS)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .commit_from_file(file)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_separated_from_letters_only() {
        let tokens = ["\\alpha", "x", "2", "\\frac", "{"]
            .map(str::to_owned)
            .into();
        assert_eq!(
            Tokenizer { tokens }.latex(&[0, 1, 0, 2, 3, 4]),
            "\\alpha x\\alpha2\\frac{"
        );
    }

    #[test]
    #[ignore = "downloads the model"]
    fn the_downloaded_model_reads_a_formula() {
        crate::models::fetch_if_missing(ModelId::Formula).unwrap();
        let mut recognizer = Recognizer::load(&ModelId::Formula.folder().unwrap()).unwrap();
        let line = |from: Point, to: Point| {
            (0..=8)
                .map(|i| f64::from(i) / 8.)
                .map(|t| (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t))
                .collect::<Vec<_>>()
        };
        let strokes = vec![
            line((20., 0.), (20., 60.)),
            line((65., 30.), (105., 30.)),
            line((85., 10.), (85., 50.)),
            line((140., 0.), (140., 60.)),
        ];
        assert_eq!(recognizer.recognize(Request { strokes }).unwrap(), "1+1");
    }
}
