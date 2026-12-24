//! Voz en Windows, con las voces instaladas en el sistema. Todo ocurre en la computadora.

use super::{PlatformEvent, desktop::push_event};
use crate::model::speech::Voice;
use eframe::egui;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use windows::Foundation::TypedEventHandler;
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{IMediaPlaybackSource, MediaPlayer};
use windows::Media::SpeechSynthesis::SpeechSynthesizer;
use windows::core::{HSTRING, Result};

/// Qué hacer si no se encontró ninguna voz.
pub const NO_VOICES: &str = "No hay voces instaladas. Se agregan en Configuración → Hora e \
                             idioma → Voz → Agregar voces.";

enum Order {
    Speak {
        token: u32,
        text: String,
        voice: String,
        rate: f32,
    },
    Stop,
}

/// Hilo que habla. Se crea la primera vez que hace falta.
static SPEAKER: Mutex<Option<Sender<Order>>> = Mutex::new(None);

/// Busca las voces en otro hilo. Llegan como `PlatformEvent::Voices`.
pub fn find_voices(ctx: &egui::Context) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let voices = voices().unwrap_or_else(|e| {
            log::warn!("No se pudieron leer las voces: {e}");
            Vec::new()
        });
        push_event(&ctx, PlatformEvent::Voices(voices));
    });
}

fn voices() -> Result<Vec<Voice>> {
    SpeechSynthesizer::AllVoices()?
        .into_iter()
        .map(|v| {
            Ok(Voice {
                id: v.Id()?.to_string(),
                name: v.DisplayName()?.to_string(),
                language: v.Language()?.to_string(),
            })
        })
        .collect()
}

/// Dice una frase, cortando la anterior. Al terminar llega `PlatformEvent::Spoken`.
pub fn speak(ctx: &egui::Context, token: u32, text: &str, voice: &str, rate: f32) {
    let order = Order::Speak {
        token,
        text: text.to_owned(),
        voice: voice.to_owned(),
        rate,
    };
    let mut speaker = SPEAKER.lock().unwrap_or_else(PoisonError::into_inner);
    let order = match &*speaker {
        Some(sender) => match sender.send(order) {
            Ok(()) => return,
            // El hilo anterior terminó por un error: se prueba con otro.
            Err(e) => e.0,
        },
        None => order,
    };
    let (sender, receiver) = channel();
    let _ = sender.send(order);
    *speaker = Some(sender);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        if let Err(e) = run(&ctx, &receiver) {
            let message = format!("Windows no pudo usar la voz: {}", e.message());
            push_event(&ctx, PlatformEvent::SpeechError(message));
        }
    });
}

pub fn stop_speaking() {
    let speaker = SPEAKER.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(sender) = &*speaker {
        let _ = sender.send(Order::Stop);
    }
}

fn run(ctx: &egui::Context, orders: &Receiver<Order>) -> Result<()> {
    let synthesizer = SpeechSynthesizer::new()?;
    let player = MediaPlayer::new()?;
    // Que no aparezca como música en los controles multimedia de Windows.
    player.CommandManager()?.SetIsEnabled(false)?;
    // Frase que está sonando; 0 si ninguna.
    let playing = Arc::new(AtomicU32::new(0));
    let (ended, ended_ctx) = (playing.clone(), ctx.clone());
    player.MediaEnded(&TypedEventHandler::new(move |_, _| {
        let token = ended.swap(0, Ordering::SeqCst);
        if token != 0 {
            push_event(&ended_ctx, PlatformEvent::Spoken(token));
        }
        Ok(())
    }))?;
    let (failed, failed_ctx) = (playing.clone(), ctx.clone());
    player.MediaFailed(&TypedEventHandler::new(move |_, _| {
        if failed.swap(0, Ordering::SeqCst) != 0 {
            let message = "Windows no pudo reproducir la voz. Revisá que haya parlantes o \
                           auriculares conectados.";
            push_event(&failed_ctx, PlatformEvent::SpeechError(message.into()));
        }
        Ok(())
    }))?;

    while let Ok(mut order) = orders.recv() {
        // Si se acumularon, solo importa el último.
        while let Ok(newer) = orders.try_recv() {
            order = newer;
        }
        playing.store(0, Ordering::SeqCst);
        player.Pause()?;
        let Order::Speak {
            token,
            text,
            voice,
            rate,
        } = order
        else {
            player.SetSource(None::<&IMediaPlaybackSource>)?;
            continue;
        };
        for v in SpeechSynthesizer::AllVoices()? {
            if v.Id()? == HSTRING::from(&voice) {
                synthesizer.SetVoice(&v)?;
            }
        }
        synthesizer.Options()?.SetSpeakingRate(rate.into())?;
        let stream = synthesizer
            .SynthesizeTextToStreamAsync(&HSTRING::from(text))?
            .join()?;
        let kind = stream.ContentType()?;
        player.SetSource(&MediaSource::CreateFromStream(&stream, &kind)?)?;
        playing.store(token, Ordering::SeqCst);
        player.Play()?;
    }
    Ok(())
}
