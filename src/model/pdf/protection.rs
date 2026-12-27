//! Protección con contraseña: qué permite un documento, y cómo se cifra uno nuevo.
//!
//! Lo que se escribe usa AES de 256 bits (PDF 2.0, "revisión 6"). Leer lo cifrado es tarea
//! del motor; acá solo se averigua quién puede cambiar qué.

use super::Document;
use super::update::{Update, dict_entries, string_bytes};
use aes::cipher::{BlockEncryptMut, KeyInit, KeyIvInit, block_padding};
use md5::{Digest, Md5};
use sha2::{Sha256, Sha384, Sha512};
use std::collections::HashMap;
use std::ops::Range;
use unicode_normalization::UnicodeNormalization;

type Aes128Cbc = cbc::Encryptor<aes::Aes128>;
type Aes256Cbc = cbc::Encryptor<aes::Aes256>;

/// Permisos que tienen que estar todos para poder hacer cualquier cosa con el documento:
/// imprimir, modificar, copiar, anotar y, desde la revisión 3, los más específicos.
const ALL_OLD: u32 = 0b11_1100;
const ALL: u32 = 0b1111_0011_1100;

const PADDING: [u8; 32] = [
    0x28, 0xBF, 0x4E, 0x5E, 0x4E, 0x75, 0x8A, 0x41, 0x64, 0x00, 0x4E, 0x56, 0xFF, 0xFA, 0x01, 0x08,
    0x2E, 0x2E, 0x00, 0xB6, 0xD0, 0x68, 0x3E, 0x80, 0x2F, 0x0C, 0xA9, 0xFE, 0x64, 0x53, 0x69, 0x7A,
];

/// Diccionario /Encrypt.
struct Encryption {
    data: Vec<u8>,
    entries: HashMap<String, Range<usize>>,
    id: Vec<u8>,
}

impl Encryption {
    fn read(doc: &Document) -> Option<Self> {
        let update = Update::new(doc).ok()?;
        let data = update.encryption()?;
        let entries = dict_entries(&data)?.into_iter().collect();
        let id = update.first_id();
        let id = string_bytes(format!("<{id}>").as_bytes());
        Some(Self { data, entries, id })
    }

    fn raw(&self, key: &str) -> Option<&[u8]> {
        Some(&self.data[self.entries.get(key)?.clone()])
    }

    fn number(&self, key: &str) -> Option<i64> {
        std::str::from_utf8(self.raw(key)?)
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    fn string(&self, key: &str) -> Vec<u8> {
        self.raw(key).map(string_bytes).unwrap_or_default()
    }

    fn is_unrestricted(&self) -> bool {
        let all = if self.number("R").unwrap_or(0) < 3 {
            ALL_OLD
        } else {
            ALL
        };
        self.number("P").is_some_and(|p| p as u32 & all == all)
    }

    /// ¿Es la contraseña de propietario, la que da todos los permisos?
    fn is_owner(&self, password: &str) -> bool {
        if password.is_empty() {
            return false;
        }
        let revision = self.number("R").unwrap_or(0);
        let (owner, user) = (self.string("O"), self.string("U"));
        if revision >= 5 {
            let password = password.as_bytes();
            let password = &password[..password.len().min(127)];
            let (Some(owner), Some(user)) = (owner.get(..48), user.get(..48)) else {
                return false;
            };
            return hash(password, &owner[32..40], user, revision) == owner[..32];
        }
        // La contraseña de propietario descifra la de usuario, y esa se puede comprobar.
        let Some(password) = latin(password) else {
            return false;
        };
        let length = match self.number("V") {
            Some(1) => 5,
            Some(4) => self.number("Length").unwrap_or(128) as usize / 8,
            _ => self.number("Length").unwrap_or(40) as usize / 8,
        };
        if !(1..=16).contains(&length) || user.len() < 32 {
            return false;
        }
        let mut key = Md5::digest(pad(&password)).to_vec();
        if revision >= 3 {
            for _ in 0..50 {
                key = Md5::digest(&key).to_vec();
            }
        }
        let rounds: Vec<u8> = if revision == 2 {
            vec![0]
        } else {
            (0..20).rev().collect()
        };
        let user_password = rc4_rounds(&key[..length], &owner, &rounds);
        self.is_user(&user_password, revision, length, &owner, &user)
    }

    /// Revisiones 2 a 4 (algoritmos 2, 4 y 5 de la norma).
    fn is_user(&self, password: &[u8], revision: i64, length: usize, o: &[u8], u: &[u8]) -> bool {
        let mut input = pad(password).to_vec();
        input.extend(o);
        input.extend((self.number("P").unwrap_or(0) as u32).to_le_bytes());
        input.extend(&self.id);
        if revision >= 4 && self.raw("EncryptMetadata") == Some(b"false") {
            input.extend([0xFF; 4]);
        }
        let mut key = Md5::digest(&input).to_vec();
        if revision >= 3 {
            for _ in 0..50 {
                key = Md5::digest(&key[..length]).to_vec();
            }
        }
        let key = &key[..length];
        if revision == 2 {
            return rc4_rounds(key, &PADDING, &[0]) == u;
        }
        let check = Md5::digest([&PADDING[..], &self.id].concat());
        let rounds: Vec<u8> = (0..20).collect();
        u.get(..16) == Some(&rc4_rounds(key, &check, &rounds)[..])
    }
}

impl Document {
    /// Si el usuario puede hacer lo que quiera con el documento: no está protegido, no tiene
    /// restricciones, o se abrió con la contraseña de propietario.
    pub fn has_all_rights(&self) -> bool {
        !self.is_encrypted() || self.gives_all_rights(&self.password)
    }

    /// Lo mismo, si se lo hubiera abierto con esta contraseña.
    pub fn gives_all_rights(&self, password: &str) -> bool {
        Encryption::read(self).is_some_and(|e| e.is_unrestricted() || e.is_owner(password))
    }

    /// Error si el documento está protegido: para reescribirlo hay que quitar eso antes.
    pub fn require_open(&self) -> Result<(), String> {
        if self.is_encrypted() {
            Err(
                "Este PDF está protegido. Primero hay que quitarle la contraseña, en ⚙ → \
                 Herramientas → Contraseña."
                    .into(),
            )
        } else {
            Ok(())
        }
    }
}

/// Letras fuera de este alfabeto no se podían usar en las contraseñas viejas.
fn latin(text: &str) -> Option<Vec<u8>> {
    text.chars().map(|c| u8::try_from(c).ok()).collect()
}

fn pad(password: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    let length = password.len().min(32);
    out[..length].copy_from_slice(&password[..length]);
    out[length..].copy_from_slice(&PADDING[..32 - length]);
    out
}

fn rc4_rounds(key: &[u8], data: &[u8], rounds: &[u8]) -> Vec<u8> {
    let mut data = data.to_vec();
    for round in rounds {
        let key: Vec<u8> = key.iter().map(|b| b ^ round).collect();
        rc4(&key, &mut data);
    }
    data
}

fn rc4(key: &[u8], data: &mut [u8]) {
    let mut s: Vec<u8> = (0..=255).collect();
    let mut j = 0;
    for i in 0..256 {
        j = (j + usize::from(s[i]) + usize::from(key[i % key.len()])) % 256;
        s.swap(i, j);
    }
    let (mut i, mut j) = (0, 0);
    for b in data {
        i = (i + 1) % 256;
        j = (j + usize::from(s[i])) % 256;
        s.swap(i, j);
        *b ^= s[(usize::from(s[i]) + usize::from(s[j])) % 256];
    }
}

/// Resumen de una contraseña (algoritmo 2.B).
fn hash(password: &[u8], salt: &[u8], user: &[u8], revision: i64) -> [u8; 32] {
    let mut k = Sha256::digest([password, salt, user].concat()).to_vec();
    let mut round = 0_u32;
    // La revisión 5 no llegó a la norma: era solo ese primer paso.
    let mut more = revision >= 6;
    while more {
        let input = [password, &k, user].concat().repeat(64);
        let cipher = Aes128Cbc::new_from_slices(&k[..16], &k[16..32]).expect("largos fijos");
        let e = cipher.encrypt_padded_vec_mut::<block_padding::NoPadding>(&input);
        k = match e[..16].iter().map(|&b| u32::from(b)).sum::<u32>() % 3 {
            0 => Sha256::digest(&e).to_vec(),
            1 => Sha384::digest(&e).to_vec(),
            _ => Sha512::digest(&e).to_vec(),
        };
        round += 1;
        more = round < 64 || u32::from(e[e.len() - 1]) > round - 32;
    }
    k.truncate(32);
    k.try_into().expect("al menos 32 bytes")
}

/// Clave nueva para cifrar un documento.
pub struct Key {
    key: [u8; 32],
    /// Diccionario /Encrypt que le corresponde.
    pub dict: String,
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut out = [0; N];
    getrandom::fill(&mut out).map_err(|e| format!("No se pudo crear la clave: {e}"))?;
    Ok(out)
}

impl Key {
    /// Sirve la misma contraseña para abrirlo y para cambiarlo.
    pub fn new(password: &str) -> Result<Self, String> {
        let password: String = password.nfkc().collect();
        let password = &password.as_bytes()[..password.len().min(127)];
        let key: [u8; 32] = random()?;
        let salts: [u8; 32] = random()?;
        let wrap = |by: [u8; 32]| {
            let cipher = Aes256Cbc::new(&by.into(), &[0; 16].into());
            cipher.encrypt_padded_vec_mut::<block_padding::NoPadding>(&key)
        };
        let (check, own) = (&salts[..8], &salts[8..16]);
        let u = [&hash(password, check, &[], 6)[..], check, own].concat();
        let ue = wrap(hash(password, own, &[], 6));
        let (check, own) = (&salts[16..24], &salts[24..]);
        let o = [&hash(password, check, &u, 6)[..], check, own].concat();
        let oe = wrap(hash(password, own, &u, 6));

        // -4: todos los permisos.
        let mut perms = [0xFF; 16];
        perms[0] = 0xFC;
        perms[8..12].copy_from_slice(b"Tadb");
        perms[12..].copy_from_slice(&random::<4>()?);
        let mut perms = aes::Block::from(perms);
        aes::Aes256::new(&key.into()).encrypt_block_mut(&mut perms);

        let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02X}")).collect::<String>();
        let dict = format!(
            "<< /Filter /Standard /V 5 /R 6 /Length 256 /P -4 /EncryptMetadata true /CF << \
             /StdCF << /AuthEvent /DocOpen /CFM /AESV3 /Length 32 >> >> /StmF /StdCF /StrF \
             /StdCF /U <{}> /UE <{}> /O <{}> /OE <{}> /Perms <{}> >>",
            hex(&u),
            hex(&ue),
            hex(&o),
            hex(&oe),
            hex(&perms)
        );
        Ok(Self { key, dict })
    }

    /// Cifra un texto o el contenido de un objeto.
    pub fn encrypt(&self, data: &[u8]) -> Result<Vec<u8>, String> {
        let iv: [u8; 16] = random()?;
        let cipher = Aes256Cbc::new(&self.key.into(), &iv.into());
        let mut out = iv.to_vec();
        out.extend(cipher.encrypt_padded_vec_mut::<block_padding::Pkcs7>(data));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rc4_coincide_con_el_ejemplo_conocido() {
        let mut data = b"Plaintext".to_vec();
        rc4(b"Key", &mut data);
        assert_eq!(data, [0xBB, 0xF3, 0x16, 0xE8, 0xD9, 0x40, 0xAF, 0x0A, 0xD3]);
    }

    #[test]
    fn cada_clave_es_distinta() {
        let (a, b) = (Key::new("ñandú").unwrap(), Key::new("ñandú").unwrap());
        assert_ne!(a.dict, b.dict);
        assert_ne!(a.encrypt(b"x").unwrap(), a.encrypt(b"x").unwrap());
        assert_eq!(a.encrypt(&[7; 32]).unwrap().len(), 16 + 48);
    }
}
