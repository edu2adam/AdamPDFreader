//! Imágenes de las páginas en la memoria de vídeo.

use crate::model::pdf::render::{Job, JobKind, Rendered};
use crate::platform::IS_MOBILE;
use eframe::egui;
use std::collections::HashMap;

/// Memoria de vídeo para páginas; al pasarse se descartan las menos usadas.
const TEXTURE_BUDGET: usize = if IS_MOBILE { 120 << 20 } else { 320 << 20 };

/// Clase de textura: cada página guarda como mucho una de cada una.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    Page,
    Region,
    Thumbnail,
    Presentation,
}

impl From<JobKind> for Slot {
    fn from(kind: JobKind) -> Self {
        match kind {
            JobKind::Page => Self::Page,
            JobKind::Region { .. } => Self::Region,
            JobKind::Thumbnail => Self::Thumbnail,
            JobKind::Presentation => Self::Presentation,
        }
    }
}

pub struct Texture {
    pub job: Job,
    /// `None` si la página no se pudo dibujar.
    pub handle: Option<egui::TextureHandle>,
    last_used: u64,
}

#[derive(Default)]
pub struct Textures {
    entries: HashMap<(usize, Slot), Texture>,
    /// Lo que hace falta dibujar, en orden de prioridad. Se rearma en cada cuadro.
    wanted: Vec<Job>,
    frame: u64,
}

impl Textures {
    /// Empieza un cuadro: sube a la memoria de vídeo lo que terminaron los hilos.
    pub fn begin_frame(&mut self, ctx: &egui::Context, images: Vec<Rendered>) {
        self.frame += 1;
        for done in images {
            let handle = done.image.map(|image| {
                ctx.load_texture(
                    format!("pagina-{}", done.job.page),
                    image,
                    egui::TextureOptions::LINEAR,
                )
            });
            self.entries.insert(
                (done.job.page, done.job.kind.into()),
                Texture {
                    job: done.job,
                    handle,
                    last_used: self.frame,
                },
            );
        }
    }

    /// Deja solo lo del último cuadro: el documento pasa a segundo plano.
    pub fn park(&mut self) {
        let frame = self.frame;
        self.entries.retain(|_, t| t.last_used >= frame);
        self.wanted.clear();
    }

    pub fn entry(&self, page: usize, slot: Slot) -> Option<&Texture> {
        self.entries.get(&(page, slot))
    }

    /// La textura para este dibujo. Si no está al día y ya `settled` (no hay un zoom en
    /// curso), la pide; mientras tanto devuelve la que haya, aunque sea de otra resolución.
    pub fn get(&mut self, job: Job, settled: bool) -> Option<egui::TextureHandle> {
        let entry = self.entries.get_mut(&(job.page, job.kind.into()));
        let up_to_date = entry.as_ref().is_some_and(|t| t.job == job);
        if !up_to_date && (settled || entry.is_none()) {
            self.wanted.push(job);
        }
        let entry = entry?;
        entry.last_used = self.frame;
        let usable = entry.job.rotation == job.rotation && entry.job.invert == job.invert;
        entry.handle.clone().filter(|_| usable)
    }

    /// Termina el cuadro: libera las texturas viejas y devuelve los dibujos que faltan.
    pub fn end_frame(&mut self) -> Vec<Job> {
        // Orden: páginas, zonas y al final miniaturas; dentro de cada grupo, como se pidieron.
        let mut wanted = std::mem::take(&mut self.wanted);
        wanted.sort_by_key(|job| match job.kind {
            JobKind::Page | JobKind::Presentation => 0,
            JobKind::Region { .. } => 1,
            JobKind::Thumbnail => 2,
        });

        let bytes = |t: &Texture| t.handle.as_ref().map_or(0, |h| h.byte_size());
        let mut total: usize = self.entries.values().map(bytes).sum();
        if total > TEXTURE_BUDGET {
            let mut old: Vec<_> = self
                .entries
                .iter()
                .filter(|(_, t)| t.last_used + 1 < self.frame)
                .map(|(&key, t)| (t.last_used, key, bytes(t)))
                .collect();
            old.sort_unstable_by_key(|&(used, _, _)| used);
            for (_, key, size) in old {
                if total <= TEXTURE_BUDGET {
                    break;
                }
                self.entries.remove(&key);
                total -= size;
            }
        }
        wanted
    }
}
