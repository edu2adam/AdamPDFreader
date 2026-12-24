//! Lectura en voz alta: va pasando frase por frase y página por página.

use super::{App, Command};
use crate::model::document::OpenDocument;
use crate::model::speech::{
    MAX_RATE, MIN_RATE, Reading, Sentence, Start, choose_voice, guess_language, sentences,
};
use crate::platform::{self, PlatformEvent};
use eframe::egui;

impl App {
    /// Empieza a leer: lo seleccionado o, si no hay nada, desde lo primero que se ve.
    fn start_reading(&mut self, ctx: &egui::Context) {
        let Some(document) = self.model.tabs.current_mut() else {
            return;
        };
        if let Some(selection) = document.selection.take() {
            let first = selection.anchor.min(selection.head);
            let start = Start::At(first.1);
            self.read_from(ctx, first.0, start, Some(selection));
        } else {
            let place = document.navigation.place().unwrap_or_default();
            self.read_from(ctx, place.page, Start::Below(place.y), None);
        }
    }

    fn read_from(
        &mut self,
        ctx: &egui::Context,
        page: usize,
        start: Start,
        only: Option<crate::model::selection::Selection>,
    ) {
        self.stop_reading();
        let Some(id) = self.model.tabs.current_id() else {
            return;
        };
        self.model.reading = Some(Reading::new(id, page, start, only));
        if self.model.voices.is_none() {
            platform::find_voices(ctx);
        }
        ctx.request_repaint();
    }

    pub(super) fn stop_reading(&mut self) {
        if self.model.reading.take().is_some() {
            platform::stop_speaking();
        }
    }

    /// Calla la frase actual, para repetirla de otra manera o decir otra.
    fn interrupt(&mut self) {
        if let Some(reading) = &mut self.model.reading
            && std::mem::take(&mut reading.speaking)
        {
            platform::stop_speaking();
        }
    }

    pub(super) fn execute_reading(&mut self, ctx: &egui::Context, command: Command) {
        match command {
            Command::Read => match &self.model.reading {
                Some(reading) => {
                    let paused = reading.paused;
                    self.execute_reading(ctx, Command::PauseReading(!paused));
                }
                None => self.start_reading(ctx),
            },
            Command::ReadFrom(page, x, y) => {
                let document = self.model.tabs.current();
                let text = document.and_then(|d| d.texts.get(&page));
                let start = text.and_then(|t| t.caret_at(x, y));
                let start = start.map_or(Start::First, Start::At);
                self.read_from(ctx, page, start, None);
            }
            Command::PauseReading(pause) => {
                if pause {
                    self.interrupt();
                }
                if let Some(reading) = &mut self.model.reading {
                    reading.paused = pause;
                }
            }
            Command::StopReading => self.stop_reading(),
            Command::NextSentence => {
                self.interrupt();
                if let Some(reading) = &mut self.model.reading {
                    reading.index += 1;
                }
            }
            Command::PreviousSentence => {
                self.interrupt();
                if let Some(reading) = &mut self.model.reading {
                    if reading.index > 0 {
                        reading.index -= 1;
                    } else if reading.page > 0 && reading.only.is_none() {
                        reading.turn_to(reading.page - 1, Start::Last);
                    }
                }
            }
            Command::SetRate(rate) => {
                self.model.preferences.rate = rate.clamp(MIN_RATE, MAX_RATE);
                self.interrupt();
            }
            Command::SetVoice(voice) => {
                self.model.preferences.voice = voice;
                self.interrupt();
            }
            _ => {}
        }
    }

    pub(super) fn handle_speech_event(&mut self, event: PlatformEvent) {
        match event {
            PlatformEvent::Voices(voices) => {
                if voices.is_empty() {
                    self.stop_reading();
                    self.model.error = Some(("No se puede leer", platform::NO_VOICES.into()));
                    // Queda sin saber, para volver a buscar si el usuario instala una.
                    self.model.voices = None;
                } else {
                    self.model.voices = Some(voices);
                }
            }
            // Las frases interrumpidas ya no interesan.
            PlatformEvent::Spoken(token) if token == self.spoken => {
                if let Some(reading) = &mut self.model.reading
                    && std::mem::take(&mut reading.speaking)
                {
                    reading.index += 1;
                }
            }
            PlatformEvent::SpeechError(message) if self.model.reading.is_some() => {
                self.stop_reading();
                self.model.error = Some(("No se puede leer", message));
            }
            _ => {}
        }
    }

    /// Se llama en cada cuadro: si hace falta, dice la frase que sigue.
    pub(super) fn keep_reading(&mut self, ctx: &egui::Context) {
        let model = &mut self.model;
        let Some(reading) = &mut model.reading else {
            return;
        };
        let Some(document) = (model.tabs.current_mut()).filter(|d| d.id() == reading.document)
        else {
            self.stop_reading();
            return;
        };
        let Some(voices) = &model.voices else {
            return; // todavía se están buscando
        };
        if reading.speaking {
            return;
        }
        let last = reading
            .only
            .map_or(document.doc.page_count() - 1, |s| s.anchor.0.max(s.head.0));
        while reading.current().is_none() {
            if reading.sentences.is_some() {
                if reading.page >= last {
                    let started = reading.started;
                    self.stop_reading();
                    let text = if started {
                        "Fin de la lectura"
                    } else {
                        "No hay texto para leer de acá en adelante"
                    };
                    self.notify(ctx, text);
                    return;
                }
                reading.turn_to(reading.page + 1, Start::First);
            }
            let Some(found) = page_sentences(document, reading) else {
                // Falta extraer el texto de la página o de sus vecinas.
                ctx.request_repaint_after_secs(0.05);
                return;
            };
            let chars = &document.texts[&reading.page].chars;
            reading.load(found, chars);
        }
        let Some(sentence) = reading.current().cloned() else {
            return;
        };
        // Una sola vez por frase: en pausa, el usuario puede ir a mirar otra parte.
        let place = Some((reading.page, reading.index));
        if reading.followed != place {
            follow(document, reading.page, &sentence, reading.started);
            reading.followed = place;
        }
        reading.started = true;
        if reading.paused {
            return;
        }

        let preferences = &model.preferences;
        let sample = document.texts.get(&reading.page);
        let sample: String = sample.map_or_else(String::new, |t| t.text(0..t.chars.len()));
        let language = guess_language(&sample);
        let voice = choose_voice(voices, &preferences.voice, language);
        let voice = voice.map_or("", |v| &v.id);
        self.spoken = self.spoken.wrapping_add(1).max(1);
        platform::speak(ctx, self.spoken, &sentence.text, voice, preferences.rate);
        reading.speaking = true;
    }
}

/// Frases de la página en curso; `None` si todavía falta algún texto.
fn page_sentences(document: &mut OpenDocument, reading: &Reading) -> Option<Vec<Sentence>> {
    let page = reading.page;
    let count = document.doc.page_count();
    // Las vecinas sirven para reconocer encabezados y pies.
    let near = page.saturating_sub(2)..(page + 3).min(count);
    if near.clone().any(|p| !document.texts.contains_key(&p)) {
        // La última pedida pasa adelante: la que se va a leer.
        document.request_texts(near.filter(|&p| p != page).chain([page]));
        return None;
    }
    let chars = &document.texts[&page].chars;
    let limits = match reading.only {
        Some(selection) => selection.range_in(page, chars.len()).unwrap_or(0..0),
        None => 0..chars.len(),
    };
    let neighbors: Vec<_> = near
        .filter(|&p| p != page)
        .map(|p| document.texts[&p].chars.as_slice())
        .collect();
    let height = document.doc.sizes[page].1;
    Some(sentences(chars, height, limits, &neighbors))
}

/// Mueve la vista para que se vea la frase, salvo que el usuario esté mirando otra parte.
fn follow(document: &mut OpenDocument, page: usize, sentence: &Sentence, started: bool) {
    let text = &document.texts[&page];
    let rects = text.highlight_rects(sentence.range.clone());
    let Some(first) = rects.first() else { return };
    let bottom = rects.iter().fold(first[3], |y, r| y.max(r[3]));
    let navigation = &document.navigation;
    if navigation.shows(page, first[1], bottom) {
        return;
    }
    // Al avanzar, la frase siguiente está apenas afuera de la pantalla.
    if !started || navigation.is_near(page, first[1]) {
        let y = navigation.with_context(first[1]);
        document.go_to(crate::model::pdf::Destination { page, y: Some(y) });
    }
}
