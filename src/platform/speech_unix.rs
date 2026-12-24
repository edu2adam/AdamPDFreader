//! Voz en Linux y macOS, con los programas que traen los sistemas: `say` en macOS, y
//! Speech Dispatcher o eSpeak en Linux.

use super::{PlatformEvent, desktop::push_event};
use crate::model::speech::Voice;
use eframe::egui;
use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// Qué hacer si no se encontró ninguna voz.
#[cfg(target_os = "macos")]
pub const NO_VOICES: &str = "No hay voces instaladas. Se agregan en Ajustes del Sistema → \
                             Accesibilidad → Contenido hablado.";
#[cfg(not(target_os = "macos"))]
pub const NO_VOICES: &str = "Falta un programa de voz. En Ubuntu o Debian se instala con: \
                             sudo apt install speech-dispatcher espeak-ng";

/// La frase que se está diciendo: su número y el programa que habla.
static CURRENT: Mutex<Option<(u32, Child)>> = Mutex::new(None);

fn current<T>(f: impl FnOnce(&mut Option<(u32, Child)>) -> T) -> T {
    f(&mut CURRENT.lock().unwrap_or_else(PoisonError::into_inner))
}

fn output(program: &str, arguments: &[&str]) -> String {
    Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Busca las voces en otro hilo. Llegan como `PlatformEvent::Voices`.
pub fn find_voices(ctx: &egui::Context) {
    let ctx = ctx.clone();
    std::thread::spawn(move || push_event(&ctx, PlatformEvent::Voices(voices())));
}

#[cfg(target_os = "macos")]
fn voices() -> Vec<Voice> {
    parse_say(&output("say", &["-v", "?"]))
}

#[cfg(not(target_os = "macos"))]
fn voices() -> Vec<Voice> {
    let voices = parse_dispatcher(&output("spd-say", &["-L"]));
    if !voices.is_empty() {
        return voices;
    }
    ["espeak-ng", "espeak"]
        .into_iter()
        .map(|program| parse_espeak(program, &output(program, &["--voices"])))
        .find(|voices| !voices.is_empty())
        .unwrap_or_default()
}

/// `Paulina             es_MX    # Hola, me llamo Paulina.`
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_say(text: &str) -> Vec<Voice> {
    text.lines()
        .filter_map(|line| {
            let line = line.split('#').next()?.trim_end();
            let (name, language) = line.rsplit_once(char::is_whitespace)?;
            let name = name.trim();
            (!name.is_empty()).then(|| Voice {
                id: name.to_owned(),
                name: name.to_owned(),
                language: language.to_owned(),
            })
        })
        .collect()
}

/// Columnas `NAME LANGUAGE VARIANT`, con una línea de títulos.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn parse_dispatcher(text: &str) -> Vec<Voice> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            let [name @ .., language, _variant] = &words[..] else {
                return None;
            };
            let name = name.join(" ");
            (!name.is_empty()).then(|| Voice {
                id: format!("spd-say\t{language}\t{name}"),
                name,
                language: (*language).to_owned(),
            })
        })
        .collect()
}

/// ` 5  es              --/M      Spanish_(Spain)    roa/es`
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn parse_espeak(program: &str, text: &str) -> Vec<Voice> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let (_priority, language) = (words.next()?, words.next()?);
            let (_gender, name) = (words.next()?, words.next()?);
            Some(Voice {
                id: format!("{program}\t{language}"),
                name: name.replace('_', " "),
                language: language.to_owned(),
            })
        })
        .collect()
}

/// Programa que dice una frase con esa voz. Salvo Speech Dispatcher, lee el texto de la
/// entrada: así no hay que cuidarse de los que empiezan con un guion.
fn command(voice: &str, rate: f32, text: &str) -> Command {
    let words_per_minute = ((175.0 * rate) as i32).to_string();
    let parts: Vec<&str> = voice.split('\t').collect();
    match parts[..] {
        ["spd-say", language, name] => {
            // Va de -100 a 100, con 0 como normal.
            let rate = if rate < 1.0 {
                (rate - 1.0) * 200.0
            } else {
                (rate - 1.0) * 50.0
            };
            let mut command = Command::new("spd-say");
            command
                .args(["--wait", "--language", language])
                .args(["--synthesis-voice", name, "--rate"])
                .arg((rate as i32).clamp(-100, 100).to_string())
                .args(["--", text]);
            command
        }
        [program @ ("espeak-ng" | "espeak"), language] => {
            let mut command = Command::new(program);
            command.args(["--stdin", "-v", language, "-s", &words_per_minute]);
            command
        }
        _ => {
            let mut command = Command::new("say");
            command.args(["-v", voice, "-r", &words_per_minute, "-f", "-"]);
            command
        }
    }
}

/// Dice una frase, cortando la anterior. Al terminar llega `PlatformEvent::Spoken`.
pub fn speak(ctx: &egui::Context, token: u32, text: &str, voice: &str, rate: f32) {
    stop_speaking();
    let spawned = command(voice, rate, text)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            let message = format!("No se pudo usar la voz: {e}");
            push_event(ctx, PlatformEvent::SpeechError(message));
            return;
        }
    };
    // Una frase entra entera en el búfer: no hace falta otro hilo. Al soltarla se cierra.
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(text.as_bytes());
    }
    current(|c| *c = Some((token, child)));

    let ctx = ctx.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(25));
            // `None`: sigue hablando. Si ya no es esta frase, no hay nada que esperar.
            let finished = current(|c| match c {
                Some((t, child)) if *t == token => match child.try_wait() {
                    Ok(None) => None,
                    Ok(Some(status)) => Some(Some(status.success())),
                    Err(_) => Some(Some(false)),
                },
                _ => Some(None),
            });
            let event = match finished {
                None => continue,
                Some(None) => return,
                Some(Some(true)) => PlatformEvent::Spoken(token),
                Some(Some(false)) => {
                    let message = "El programa de voz del sistema dio un error.";
                    PlatformEvent::SpeechError(message.into())
                }
            };
            current(|c| *c = None);
            push_event(&ctx, event);
            return;
        }
    });
}

pub fn stop_speaking() {
    let Some((_, mut child)) = current(Option::take) else {
        return;
    };
    let _ = child.kill();
    let _ = child.wait();
    // Speech Dispatcher habla desde otro proceso: hay que avisarle aparte.
    #[cfg(not(target_os = "macos"))]
    std::thread::spawn(|| output("spd-say", &["--cancel"]));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lee_las_listas_de_voces() {
        let say = "Paulina             es_MX    # Hola\nBad News            en_US    # Hi\n";
        let voices = parse_say(say);
        assert_eq!((&*voices[0].id, &*voices[0].language), ("Paulina", "es_MX"));
        assert_eq!(voices[1].name, "Bad News");

        let spd =
            "                NAME     LANGUAGE     VARIANT\n   Spanish (Spain)       es     none\n";
        let voices = parse_dispatcher(spd);
        assert_eq!(voices.len(), 1);
        assert_eq!(voices[0].id, "spd-say\tes\tSpanish (Spain)");

        let espeak = "Pty Language       Age/Gender VoiceName          File          Other Languages\n \
                      5  es-419          --/M      Spanish_(Latin_America) roa/es-419 (es-mx 6)\n";
        let voices = parse_espeak("espeak-ng", espeak);
        assert_eq!(voices[0].id, "espeak-ng\tes-419");
        assert_eq!(voices[0].name, "Spanish (Latin America)");
        assert!(voices[0].speaks("es"));
    }
}
