//! Firma digital con certificado (PDF 32000-1, 12.8, y PAdES): firmar y comprobar firmas.
//!
//! La firma cubre el archivo entero menos el hueco donde se la guarda. Por eso tiene que ser
//! lo último que se le hace: cualquier cambio posterior se nota.

use super::annotations::{Annotation, Kind, upright_form};
use super::contents::failed;
use super::form::{literal, wrap};
use super::update::{Update, text_string};
use super::{Document, decode_text};
use chrono::{DateTime, Local, NaiveDate, TimeZone, Utc};
use cms::cert::{CertificateChoices, IssuerAndSerialNumber};
use cms::content_info::{CmsVersion, ContentInfo};
use cms::signed_data::{
    CertificateSet, EncapsulatedContentInfo, SignedData, SignerIdentifier, SignerInfo, SignerInfos,
};
use hayro::hayro_syntax::object::{Array, Dict, Name, Object, ObjectIdentifier};
use p12_keystore::KeyStore;
use p256::ecdsa::signature::hazmat::{PrehashSigner, PrehashVerifier};
use p256::pkcs8::DecodePrivateKey;
use rsa::pkcs8::DecodePublicKey;
use rsa::{Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey};
use sha2::{Digest, Sha256, Sha384, Sha512};
use std::collections::HashSet;
use x509_cert::Certificate;
use x509_cert::attr::Attribute;
use x509_cert::der::asn1::{Any, ObjectIdentifier as Oid, OctetString, SetOfVec};
use x509_cert::der::{Decode, Encode, Tag, Tagged};
use x509_cert::ext::pkix::SubjectKeyIdentifier;
use x509_cert::name::Name as X509Name;
use x509_cert::spki::AlgorithmIdentifierOwned;

const DATA: Oid = Oid::new_unwrap("1.2.840.113549.1.7.1");
const SIGNED_DATA: Oid = Oid::new_unwrap("1.2.840.113549.1.7.2");
const CONTENT_TYPE: Oid = Oid::new_unwrap("1.2.840.113549.1.9.3");
const MESSAGE_DIGEST: Oid = Oid::new_unwrap("1.2.840.113549.1.9.4");
const SIGNING_CERTIFICATE: Oid = Oid::new_unwrap("1.2.840.113549.1.9.16.2.47");
const SHA1: Oid = Oid::new_unwrap("1.3.14.3.2.26");
const SHA256: Oid = Oid::new_unwrap("2.16.840.1.101.3.4.2.1");
const SHA384: Oid = Oid::new_unwrap("2.16.840.1.101.3.4.2.2");
const SHA512: Oid = Oid::new_unwrap("2.16.840.1.101.3.4.2.3");
const RSA: Oid = Oid::new_unwrap("1.2.840.113549.1.1.1");
const RSA_PSS: Oid = Oid::new_unwrap("1.2.840.113549.1.1.10");
const ECDSA_SHA256: Oid = Oid::new_unwrap("1.2.840.10045.4.3.2");
const EC: Oid = Oid::new_unwrap("1.2.840.10045.2.1");
const COMMON_NAME: Oid = Oid::new_unwrap("2.5.4.3");
const ORGANIZATION: Oid = Oid::new_unwrap("2.5.4.10");

/// Se busca en el archivo terminado para saber dónde va cada dato.
const RANGE_GAP: &str = "/ByteRange[0 1111111111 2222222222 3333333333]";

enum PrivateKey {
    Rsa(Box<RsaPrivateKey>),
    P256(p256::ecdsa::SigningKey),
    P384(p384::ecdsa::SigningKey),
}

/// Un certificado con su clave privada. Solo está en la memoria, nunca se guarda.
pub struct Identity {
    key: PrivateKey,
    /// El de la persona primero; después, los de las autoridades que lo respaldan.
    chain: Vec<Certificate>,
    pub name: String,
    pub issuer: String,
    pub valid_from: DateTime<Local>,
    pub valid_until: DateTime<Local>,
}

#[derive(Debug, PartialEq)]
pub enum IdentityError {
    WrongPassword,
    Other(String),
}

impl Identity {
    /// Lee un archivo `.p12` o `.pfx`.
    pub fn open(data: &[u8], password: &str) -> Result<Self, IdentityError> {
        let other = |e: &str| IdentityError::Other(e.to_owned());
        if x509_cert::der::SliceReader::new(data).is_err() || data.first() != Some(&0x30) {
            return Err(other("El archivo no es un certificado .p12 o .pfx."));
        }
        let store = KeyStore::from_pkcs12(data, password);
        let store = store.map_err(|e| match e {
            p12_keystore::error::Error::UnsupportedEncryptionScheme => {
                other("El certificado está guardado con un método que no se admite.")
            }
            _ => IdentityError::WrongPassword,
        })?;
        let (_, entry) = store.private_key_chain().ok_or_else(|| {
            other("El archivo tiene el certificado, pero no la clave privada para firmar.")
        })?;
        let chain: Vec<Certificate> = (entry.chain().iter())
            .filter_map(|c| Certificate::from_der(c.as_der()).ok())
            .collect();
        let first = chain
            .first()
            .ok_or_else(|| other("El archivo no tiene ningún certificado."))?;
        let der = entry.key();
        let key = if let Ok(key) = RsaPrivateKey::from_pkcs8_der(der) {
            PrivateKey::Rsa(Box::new(key))
        } else if let Ok(key) = p256::ecdsa::SigningKey::from_pkcs8_der(der) {
            PrivateKey::P256(key)
        } else if let Ok(key) = p384::ecdsa::SigningKey::from_pkcs8_der(der) {
            PrivateKey::P384(key)
        } else {
            return Err(other(
                "El certificado usa un tipo de clave que no se admite.",
            ));
        };
        let time = |t: &x509_cert::time::Time| {
            let t = t.to_unix_duration().as_secs() as i64;
            DateTime::from_timestamp(t, 0).map_or_else(Local::now, |t| t.with_timezone(&Local))
        };
        let info = &first.tbs_certificate;
        Ok(Self {
            name: readable(&info.subject),
            issuer: readable(&info.issuer),
            valid_from: time(&info.validity.not_before),
            valid_until: time(&info.validity.not_after),
            key,
            chain,
        })
    }

    pub fn is_current(&self) -> bool {
        (self.valid_from..=self.valid_until).contains(&Local::now())
    }

    /// Firma un resumen SHA-256.
    fn sign(&self, digest: &[u8]) -> Result<(AlgorithmIdentifierOwned, Vec<u8>), String> {
        let failed = |_| "No se pudo firmar con este certificado.".to_owned();
        let algorithm = |oid, parameters| AlgorithmIdentifierOwned { oid, parameters };
        Ok(match &self.key {
            PrivateKey::Rsa(key) => (
                algorithm(RSA, Some(Any::null())),
                key.sign(Pkcs1v15Sign::new::<Sha256>(), digest)
                    .map_err(|_| failed(()))?,
            ),
            PrivateKey::P256(key) => {
                let signature: p256::ecdsa::Signature =
                    key.sign_prehash(digest).map_err(|_| failed(()))?;
                let bytes = signature.to_der().as_bytes().to_vec();
                (algorithm(ECDSA_SHA256, None), bytes)
            }
            PrivateKey::P384(key) => {
                let signature: p384::ecdsa::Signature =
                    key.sign_prehash(digest).map_err(|_| failed(()))?;
                let bytes = signature.to_der().as_bytes().to_vec();
                (algorithm(ECDSA_SHA256, None), bytes)
            }
        })
    }

    /// La firma, en el formato que se guarda en el PDF.
    fn envelope(&self, digest: &[u8]) -> Result<Vec<u8>, String> {
        self.build(digest)
            .map_err(|e| format!("No se pudo armar la firma: {e}"))
    }

    fn build(&self, digest: &[u8]) -> Result<Vec<u8>, String> {
        let text = |e: x509_cert::der::Error| e.to_string();
        let certificate = &self.chain[0];
        let attribute = |oid, value: Any| -> Result<Attribute, String> {
            let values = SetOfVec::try_from(vec![value]).map_err(text)?;
            Ok(Attribute { oid, values })
        };
        // Huella del certificado: ata la firma a este y no a otro con la misma clave.
        let hash = Sha256::digest(certificate.to_der().map_err(text)?);
        let mut reference = vec![0x30, 0x26, 0x30, 0x24, 0x30, 0x22, 0x04, 0x20];
        reference.extend(hash);
        let digest = OctetString::new(digest).map_err(text)?;
        let attributes = SetOfVec::try_from(vec![
            attribute(CONTENT_TYPE, Any::encode_from(&DATA).map_err(text)?)?,
            attribute(MESSAGE_DIGEST, Any::encode_from(&digest).map_err(text)?)?,
            attribute(
                SIGNING_CERTIFICATE,
                Any::from_der(&reference).map_err(text)?,
            )?,
        ])
        .map_err(text)?;
        let signed = Sha256::digest(attributes.to_der().map_err(text)?);
        let (signature_algorithm, signature) = self.sign(&signed)?;
        let digest_algorithm = AlgorithmIdentifierOwned {
            oid: SHA256,
            parameters: None,
        };
        let signer = SignerInfo {
            version: CmsVersion::V1,
            sid: SignerIdentifier::IssuerAndSerialNumber(IssuerAndSerialNumber {
                issuer: certificate.tbs_certificate.issuer.clone(),
                serial_number: certificate.tbs_certificate.serial_number.clone(),
            }),
            digest_alg: digest_algorithm.clone(),
            signed_attrs: Some(attributes),
            signature_algorithm,
            signature: OctetString::new(signature).map_err(text)?,
            unsigned_attrs: None,
        };
        let certificates = self.chain.iter().cloned();
        let certificates: Vec<_> = certificates.map(CertificateChoices::Certificate).collect();
        let data = SignedData {
            version: CmsVersion::V1,
            digest_algorithms: SetOfVec::try_from(vec![digest_algorithm]).map_err(text)?,
            encap_content_info: EncapsulatedContentInfo {
                econtent_type: DATA,
                econtent: None,
            },
            certificates: Some(CertificateSet(
                SetOfVec::try_from(certificates).map_err(text)?,
            )),
            crls: None,
            signer_infos: SignerInfos(SetOfVec::try_from(vec![signer]).map_err(text)?),
        };
        let content = Any::encode_from(&data).map_err(text)?;
        ContentInfo {
            content_type: SIGNED_DATA,
            content,
        }
        .to_der()
        .map_err(text)
    }
}

/// Nombre de la persona o, si no tiene, de la organización.
fn readable(name: &X509Name) -> String {
    let find = |oid: Oid| {
        let all = name.0.iter().flat_map(|part| part.0.as_slice());
        all.rev().find(|a| a.oid == oid).map(|a| any_text(&a.value))
    };
    find(COMMON_NAME)
        .or_else(|| find(ORGANIZATION))
        .unwrap_or_else(|| name.to_string())
}

fn any_text(value: &Any) -> String {
    let bytes = value.value();
    match value.tag() {
        Tag::BmpString => {
            let units: Vec<u16> = (bytes.chunks_exact(2))
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        }
        Tag::TeletexString => bytes.iter().map(|&b| char::from(b)).collect(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Lo que acompaña a la firma.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub reason: String,
    pub place: String,
    /// Página y rectángulo donde se la ve; `None` si no se ve.
    pub shown: Option<(usize, [f32; 4])>,
}

impl Document {
    /// Bytes del documento firmado.
    pub fn signed(&self, identity: &Identity, details: &Details) -> Result<Vec<u8>, String> {
        self.require_open()?;
        let now = Local::now();
        let mut update = Update::new(self)?;
        let room = identity.envelope(&[0; 32])?.len() + 256;
        let utc = now.with_timezone(&Utc).format("D:%Y%m%d%H%M%SZ");
        let mut body = format!(
            "<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/ETSI.CAdES.detached{RANGE_GAP}\
             /Contents<{}>/M({utc})/Name {}",
            "0".repeat(room * 2),
            text_string(&identity.name)
        );
        for (key, value) in [("Reason", &details.reason), ("Location", &details.place)] {
            if !value.trim().is_empty() {
                body += &format!("/{key} {}", text_string(value.trim()));
            }
        }
        body += ">>";
        let signature = update.add(body.into_bytes());

        let (page, rect) = details.shown.unwrap_or((0, [0.0; 4]));
        let raw_page = self.pdf.pages().get(page).ok_or_else(failed)?.raw();
        let page_id = raw_page.obj_id().ok_or_else(failed)?;
        let mut look = "/Rect[0 0 0 0]".to_owned();
        if details.shown.is_some() {
            let drawing = appearance(&mut update, identity, details, page, rect, now);
            let to_pdf = super::annotations::to_pdf(self, page);
            let r = super::annotations::rect_from(rect, to_pdf);
            look = format!(
                "/Rect[{:.2} {:.2} {:.2} {:.2}]/AP<</N {drawing} 0 R>>",
                r.x0, r.y0, r.x1, r.y1
            );
        }
        let names: HashSet<String> = (self.signature_fields().into_iter())
            .map(|(name, _)| name)
            .collect();
        let name = (1..)
            .map(|n| format!("Firma{n}"))
            .find(|n| !names.contains(n))
            .ok_or_else(failed)?;
        let field = update.add(
            format!(
                "<</Type/Annot/Subtype/Widget/FT/Sig/T({name})/F 132{look}/P {} {} R/V \
                 {signature} 0 R>>",
                page_id.obj_number, page_id.gen_number
            )
            .into_bytes(),
        );
        let annots = update.annotations(raw_page, &[], &[], &[field])?;
        let body = update.dict(raw_page)?;
        let body = super::update::replace_entry(&body, "Annots", &annots).ok_or_else(failed)?;
        update.replace(page_id, body);
        self.join_fields(&mut update, &[ObjectIdentifier::new(field, 0)], None, true)?;

        let mut out = update.write();
        let gap = RANGE_GAP.as_bytes();
        let at = out.windows(gap.len()).rposition(|w| w == gap);
        let at = at.ok_or_else(failed)?;
        // El hueco va entre los signos < y >, que tampoco se firman.
        let start = at + gap.len() + "/Contents".len();
        let end = start + room * 2 + 2;
        let range = format!("/ByteRange[0 {start} {end} {}", out.len() - end);
        let range = format!("{range:<width$}]", width = gap.len() - 1);
        out[at..at + gap.len()].copy_from_slice(range.as_bytes());

        let mut hash = Sha256::new();
        hash.update(&out[..start]);
        hash.update(&out[end..]);
        let envelope = identity.envelope(&hash.finalize())?;
        if envelope.len() > room {
            return Err(failed());
        }
        let hex: String = envelope.iter().map(|b| format!("{b:02X}")).collect();
        out[start + 1..start + 1 + hex.len()].copy_from_slice(hex.as_bytes());
        Ok(out)
    }

    /// Campos de firma que ya fueron firmados: el nombre y sus datos.
    fn signature_fields(&self) -> Vec<(String, Dict<'_>)> {
        let fields = self
            .catalog()
            .and_then(|c| c.get::<Dict<'_>>("AcroForm"))
            .and_then(|f| f.get::<Array<'_>>("Fields"));
        let mut out = Vec::new();
        let mut stack: Vec<(Dict<'_>, usize)> = fields
            .into_iter()
            .flat_map(|f| f.iter::<Dict<'_>>().collect::<Vec<_>>())
            .map(|d| (d, 0))
            .collect();
        while let Some((field, depth)) = stack.pop() {
            if let Some(kids) = field.get::<Array<'_>>("Kids")
                && depth < 16
            {
                stack.extend(kids.iter::<Dict<'_>>().map(|d| (d, depth + 1)));
            }
            let value = field.get::<Dict<'_>>("V");
            if let Some(value) = value.filter(|v| v.contains_key("ByteRange")) {
                out.push((string(&field, "T"), value));
            }
        }
        out
    }

    /// Todas las firmas del documento, comprobadas, de la más vieja a la más nueva.
    pub fn signatures(&self) -> Vec<Signature> {
        let data: &[u8] = self.pdf.data().as_ref();
        let fields = self.signature_fields();
        let mut all: Vec<(usize, Signature)> = fields
            .iter()
            .map(|(_, dict)| {
                let range = byte_range(dict, data);
                let end = range.map_or(0, |[_, _, end]| end);
                (end, check(dict, data, range))
            })
            .collect();
        all.sort_by_key(|(end, _)| *end);
        all.into_iter().map(|(_, s)| s).collect()
    }
}

/// Lo que se ve en la página.
fn appearance(
    update: &mut Update<'_>,
    identity: &Identity,
    details: &Details,
    page: usize,
    rect: [f32; 4],
    now: DateTime<Local>,
) -> u32 {
    const MARGIN: f32 = 5.0;
    let (width, height) = (rect[2] - rect[0], rect[3] - rect[1]);
    let mut text = format!(
        "Firmado digitalmente por\n{}\nFecha: {}",
        identity.name,
        now.format("%d/%m/%Y %H:%M")
    );
    for (label, value) in [("Motivo", &details.reason), ("Lugar", &details.place)] {
        if !value.trim().is_empty() {
            text += &format!("\n{label}: {}", value.trim());
        }
    }
    // El tamaño más grande con el que entra todo.
    let sizes = (0..=16).map(|i| 11.0 - i as f32 * 0.5);
    let mut chosen = (3.0, Vec::new());
    for size in sizes {
        let lines = wrap(&text, size, width - MARGIN * 2.0);
        let fits = lines.len() as f32 * size * 1.2 <= height - MARGIN * 2.0;
        chosen = (size, lines);
        if fits {
            break;
        }
    }
    let (size, lines) = chosen;
    let mut drawing = format!(
        "0.13 0.35 0.55 RG 0.8 w 0.4 0.4 {:.2} {:.2} re S\nBT /Helv {size:.2} Tf 0.1 g\n",
        width - 0.8,
        height - 0.8
    );
    let used = lines.len() as f32 * size * 1.2;
    let top = height - (height - used).max(0.0) / 2.0 - size * 0.95;
    for (i, line) in lines.iter().enumerate() {
        let (x, y) = if i == 0 {
            (MARGIN, top)
        } else {
            (0.0, -size * 1.2)
        };
        drawing += &format!("{x:.2} {y:.2} Td {} Tj\n", literal(line));
    }
    drawing += "ET";
    let font = "/Font<</Helv<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding\
                /WinAnsiEncoding>>>>";
    let place = Annotation::new(page, Kind::Rectangle, vec![rect], [0; 3]);
    upright_form(update, &place, font, &drawing)
}

// --- Comprobar ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Integrity {
    /// Lo firmado está igual.
    Intact,
    /// Lo firmado cambió, o la firma no corresponde.
    Broken,
    /// Usa un método que no se sabe comprobar.
    Unknown,
}

/// Una firma del documento.
#[derive(Clone, Debug, PartialEq)]
pub struct Signature {
    pub name: String,
    pub issuer: String,
    pub reason: String,
    /// Fecha que declara quien firmó.
    pub date: Option<String>,
    pub integrity: Integrity,
    /// Al archivo se le agregaron cosas después de firmarlo.
    pub changed_after: bool,
    /// El certificado lo hizo la misma persona: nadie más responde por él.
    pub self_signed: bool,
    /// El certificado ya había vencido, o todavía no valía, en la fecha declarada.
    pub out_of_date: bool,
}

fn string(dict: &Dict<'_>, key: &str) -> String {
    dict.get::<Object<'_>>(key)
        .and_then(Object::into_string)
        .map(|s| decode_text(s.as_bytes()))
        .unwrap_or_default()
}

/// Dónde está el hueco de la firma y dónde termina lo firmado. `None` si no tiene sentido:
/// los límites los dice el archivo, y podrían dejar afuera algo que se cambió.
fn byte_range(dict: &Dict<'_>, data: &[u8]) -> Option<[usize; 3]> {
    let numbers = dict.get::<Array<'_>>("ByteRange")?;
    let numbers: Vec<usize> = numbers
        .iter::<i64>()
        .map(usize::try_from)
        .collect::<Result<_, _>>()
        .ok()?;
    let [0, start, end, rest] = numbers[..] else {
        return None;
    };
    let last = end.checked_add(rest)?;
    let gap = data.get(start..end).filter(|_| last <= data.len())?;
    let inside = gap.strip_prefix(b"<")?.strip_suffix(b">")?;
    let only_hex = inside
        .iter()
        .all(|b| b.is_ascii_hexdigit() || b.is_ascii_whitespace());
    only_hex.then_some([start, end, last])
}

fn check(dict: &Dict<'_>, data: &[u8], range: Option<[usize; 3]>) -> Signature {
    let date = signing_date(&string(dict, "M"));
    let mut out = Signature {
        name: string(dict, "Name"),
        issuer: String::new(),
        reason: string(dict, "Reason"),
        date: date.map(|d| d.format("%d/%m/%Y %H:%M").to_string()),
        integrity: Integrity::Broken,
        changed_after: false,
        self_signed: false,
        out_of_date: false,
    };
    let Some([start, end, last]) = range else {
        return out;
    };
    // Después puede haber un fin de línea.
    out.changed_after = !data[last..].iter().all(u8::is_ascii_whitespace);
    let kind = dict.get::<Name<'_>>("SubFilter");
    let kind = kind.map(|k| k.as_str().to_owned()).unwrap_or_default();
    if !matches!(kind.as_str(), "adbe.pkcs7.detached" | "ETSI.CAdES.detached") {
        out.integrity = Integrity::Unknown;
        return out;
    }
    let hex: Vec<u8> = data[start + 1..end - 1]
        .iter()
        .filter_map(|&b| char::from(b).to_digit(16))
        .map(|d| d as u8)
        .collect();
    let bytes: Vec<u8> = hex.chunks_exact(2).map(|d| d[0] << 4 | d[1]).collect();
    let Some((signed, signer, certificate)) = open_envelope(&bytes) else {
        return out;
    };
    let info = &certificate.tbs_certificate;
    out.name = readable(&info.subject);
    out.issuer = readable(&info.issuer);
    out.self_signed = info.subject == info.issuer;
    if let Some(date) = date {
        let seconds = date.timestamp();
        let time = |t: &x509_cert::time::Time| t.to_unix_duration().as_secs() as i64;
        let valid = time(&info.validity.not_before)..=time(&info.validity.not_after);
        out.out_of_date = !valid.contains(&seconds);
    }
    let parts = [&data[..start], &data[end..last]];
    out.integrity = verify(&signed, &signer, &certificate, &parts);
    out
}

/// Abre la firma. Lo que sobra al final del hueco son ceros.
fn open_envelope(bytes: &[u8]) -> Option<(SignedData, SignerInfo, Certificate)> {
    let length = match *bytes.get(1)? {
        n if n < 0x80 => usize::from(n) + 2,
        n => {
            let count = usize::from(n & 0x7F);
            let size = bytes.get(2..2 + count).filter(|_| count <= 4)?;
            size.iter().fold(0, |v, &b| v << 8 | usize::from(b)) + 2 + count
        }
    };
    let info = ContentInfo::from_der(bytes.get(..length)?).ok()?;
    let signed: SignedData = info.content.decode_as().ok()?;
    let signer = signed.signer_infos.0.iter().next()?.clone();
    let certificates = signed.certificates.as_ref()?.0.iter();
    let certificate = certificates
        .filter_map(|c| match c {
            CertificateChoices::Certificate(c) => Some(c),
            CertificateChoices::Other(_) => None,
        })
        .find(|c| match &signer.sid {
            SignerIdentifier::IssuerAndSerialNumber(id) => {
                id.issuer == c.tbs_certificate.issuer
                    && id.serial_number == c.tbs_certificate.serial_number
            }
            SignerIdentifier::SubjectKeyIdentifier(id) => {
                let own = c.tbs_certificate.get::<SubjectKeyIdentifier>();
                own.is_ok_and(|own| own.is_some_and(|(_, own)| own.0 == id.0))
            }
        })?
        .clone();
    Some((signed, signer, certificate))
}

fn digest(algorithm: Oid, parts: &[&[u8]]) -> Option<Vec<u8>> {
    fn run<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
        let mut hash = D::new();
        parts.iter().for_each(|p| hash.update(p));
        hash.finalize().to_vec()
    }
    Some(match algorithm {
        SHA1 => run::<sha1::Sha1>(parts),
        SHA256 => run::<Sha256>(parts),
        SHA384 => run::<Sha384>(parts),
        SHA512 => run::<Sha512>(parts),
        _ => return None,
    })
}

fn verify(
    signed: &SignedData,
    signer: &SignerInfo,
    certificate: &Certificate,
    parts: &[&[u8]],
) -> Integrity {
    let hash = signer.digest_alg.oid;
    let Some(document) = digest(hash, parts) else {
        return Integrity::Unknown;
    };
    if signed.encap_content_info.econtent.is_some() {
        return Integrity::Unknown;
    }
    // Lo que se firma son estos datos, y uno de ellos es la huella del documento.
    let message = match &signer.signed_attrs {
        Some(attributes) => {
            let declared = attributes.iter().find(|a| a.oid == MESSAGE_DIGEST);
            let declared = declared.and_then(|a| a.values.iter().next());
            if declared.is_none_or(|d| d.value() != document) {
                return Integrity::Broken;
            }
            let Some(message) = attributes.to_der().ok().and_then(|d| digest(hash, &[&d])) else {
                return Integrity::Broken;
            };
            message
        }
        None => document,
    };
    let Ok(key) = certificate.tbs_certificate.subject_public_key_info.to_der() else {
        return Integrity::Unknown;
    };
    if signer.signature_algorithm.oid == RSA_PSS {
        return Integrity::Unknown;
    }
    let signature = signer.signature.as_bytes();
    let kind = &certificate.tbs_certificate.subject_public_key_info;
    let valid = match kind.algorithm.oid {
        RSA => {
            let scheme = match hash {
                SHA1 => Pkcs1v15Sign::new::<sha1::Sha1>(),
                SHA256 => Pkcs1v15Sign::new::<Sha256>(),
                SHA384 => Pkcs1v15Sign::new::<Sha384>(),
                _ => Pkcs1v15Sign::new::<Sha512>(),
            };
            RsaPublicKey::from_public_key_der(&key)
                .ok()
                .map(|k| k.verify(scheme, &message, signature).is_ok())
        }
        EC => {
            if let Ok(key) = p256::ecdsa::VerifyingKey::from_public_key_der(&key) {
                let signature = p256::ecdsa::Signature::from_der(signature);
                Some(signature.is_ok_and(|s| key.verify_prehash(&message, &s).is_ok()))
            } else if let Ok(key) = p384::ecdsa::VerifyingKey::from_public_key_der(&key) {
                let signature = p384::ecdsa::Signature::from_der(signature);
                Some(signature.is_ok_and(|s| key.verify_prehash(&message, &s).is_ok()))
            } else {
                None
            }
        }
        _ => None,
    };
    match valid {
        Some(true) => Integrity::Intact,
        Some(false) => Integrity::Broken,
        None => Integrity::Unknown,
    }
}

/// Lee una fecha de PDF, como `D:20261226143000-03'00'`, y la pasa a la hora de esta máquina.
fn signing_date(text: &str) -> Option<DateTime<Local>> {
    let digits = text.strip_prefix("D:").unwrap_or(text);
    let part = |from: usize, len: usize, default: u32| match digits.get(from..from + len) {
        Some(d) => d.parse().ok(),
        None => Some(default),
    };
    let year = digits.get(..4)?.parse().ok()?;
    let date = NaiveDate::from_ymd_opt(year, part(4, 2, 1)?, part(6, 2, 1)?)?;
    let time = date.and_hms_opt(part(8, 2, 0)?, part(10, 2, 0)?, part(12, 2, 0)?)?;
    let zone = digits.get(14..).unwrap_or("");
    let sign = match zone.chars().next() {
        Some('+') => 1,
        Some('-') => -1,
        Some(_) => 0,
        None => return Local.from_local_datetime(&time).earliest(),
    };
    let numbers: Vec<i64> = (zone.get(1..).unwrap_or("").split('\''))
        .filter_map(|n| n.parse().ok())
        .collect();
    let minutes = numbers.first().unwrap_or(&0) * 60 + numbers.get(1).unwrap_or(&0);
    let utc = time - chrono::Duration::minutes(sign * minutes);
    Some(utc.and_utc().with_timezone(&Local))
}
