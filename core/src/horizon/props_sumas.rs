//! Invariants of what decides whether a Horizon build downloaded from the network is
//! run: `SHA256SUMS` is only accepted with the form `<64 hex> <space> name`, the
//! signature lets no change through, and the `horizon-prepare` progress lines break
//! nothing and do not go outside 0..=1.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use ring::signature::{Ed25519KeyPair, KeyPair};

use super::api::{PrepareLine, parse_progress_line};
use super::release::{parse_sums, verify_sums};

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

fn par(semilla: u8) -> (Ed25519KeyPair, String) {
    let pair = Ed25519KeyPair::from_seed_unchecked(&[semilla; 32]).unwrap();
    let public = STANDARD.encode(pair.public_key().as_ref());
    (pair, public)
}

fn firma(pair: &Ed25519KeyPair, tag: &str, sums: &[u8]) -> String {
    let mut mensaje = format!("horizon release {tag}\n").into_bytes();
    mensaje.extend_from_slice(sums);
    STANDARD.encode(pair.sign(&mensaje).as_ref())
}

fn es_firma_invalida<T: std::fmt::Debug>(r: crate::Result<T>) -> Result<(), TestCaseError> {
    match r {
        Err(e) if e.kind() == "signature_invalid" => Ok(()),
        otro => Err(TestCaseError::fail(format!(
            "debía ser signature_invalid: {otro:?}"
        ))),
    }
}

fn hex64() -> impl Strategy<Value = String> {
    "[0-9a-fA-F]{64}"
}

fn nombre() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9._-]{1,20}"
}

fn tag() -> impl Strategy<Value = String> {
    "v[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}"
}

/// Text that looks like `SHA256SUMS` but with breakage: lengths, separators, non-hex
/// characters and stray lines.
fn texto_casi_sums() -> impl Strategy<Value = String> {
    let linea = prop_oneof![
        (hex64(), nombre()).prop_map(|(h, n)| format!("{h}  {n}")),
        (hex64(), nombre()).prop_map(|(h, n)| format!("{h} *{n}")),
        (hex64(), nombre()).prop_map(|(h, n)| format!("{h} {n}")),
        ("[0-9a-fA-F]{0,70}", ".{0,10}").prop_map(|(h, n)| format!("{h}  {n}")),
        "[0-9a-fA-Fg ]{0,80}",
        "(?s).{0,60}",
    ];
    prop::collection::vec(linea, 0..6).prop_map(|ls| ls.join("\n"))
}

proptest! {
    #![proptest_config(config(1000))]

    #[test]
    fn parse_sums_con_texto_arbitrario_no_entra_en_panico_y_da_forma_valida(
        texto in prop_oneof![any::<String>(), texto_casi_sums()],
    ) {
        if let Ok(lista) = parse_sums(&texto) {
            for (nombre, hash) in &lista {
                prop_assert!(!nombre.is_empty());
                prop_assert_eq!(hash.len(), 64);
                prop_assert!(hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
            }
            // One entry per non-empty line: none is skipped or invented.
            let no_vacias = texto.lines().filter(|l| !l.trim().is_empty()).count();
            prop_assert_eq!(lista.len(), no_vacias);
        }
    }

    /// Blank lines (or only spaces and tabs) between them are skipped, as `sha256sum -c` does.
    #[test]
    fn parse_sums_acepta_las_lineas_bien_formadas(
        lineas in prop::collection::vec(
            (hex64(), nombre(), 0..3usize, prop::sample::select(vec!["", "\n", " \n", "\t\n\n"])),
            0..6,
        ),
    ) {
        let texto: String = lineas
            .iter()
            .map(|(h, n, sep, blancos)| format!("{blancos}{h}{}{n}\n", ["  ", " *", "  "][*sep]))
            .collect();
        let lista = parse_sums(&texto).unwrap();
        let esperado: Vec<(String, String)> = lineas
            .iter()
            .map(|(h, n, _, _)| (n.clone(), h.to_ascii_lowercase()))
            .collect();
        prop_assert_eq!(lista, esperado);
    }

    #[test]
    fn parse_sums_rechaza_hashes_de_otra_longitud(
        hex in "[0-9a-f]{1,100}",
        n in nombre(),
    ) {
        prop_assume!(hex.len() != 64);
        let texto = format!("{hex}  {n}\n");
        prop_assert!(parse_sums(&texto).is_err());
    }

    #[test]
    fn parse_sums_rechaza_un_caracter_que_no_es_hex(
        hex in hex64(),
        pos in 0..64usize,
        malo in "[g-zG-Z!#%\\-_.]",
        n in nombre(),
    ) {
        let mut h = hex.into_bytes();
        h[pos] = malo.as_bytes()[0];
        let h = String::from_utf8(h).unwrap();
        let texto = format!("{h}  {n}\n");
        prop_assert!(parse_sums(&texto).is_err());
    }

    #[test]
    fn firma_valida_acepta_y_devuelve_la_lista_firmada(
        t in tag(),
        lineas in prop::collection::vec((hex64(), nombre()), 0..5),
    ) {
        let (pair, public) = par(7);
        let sums: String = lineas.iter().map(|(h, n)| format!("{h}  {n}\n")).collect();
        let sig = firma(&pair, &t, sums.as_bytes());
        let lista = verify_sums(&t, sums.as_bytes(), &sig, &[&public]).unwrap();
        prop_assert_eq!(lista, parse_sums(&sums).unwrap());
    }

    #[test]
    fn verify_sums_rechaza_cualquier_byte_cambiado_de_la_lista(
        t in tag(),
        sums in prop::collection::vec(any::<u8>(), 1..200),
        pos in any::<prop::sample::Index>(),
        xor in 1u8..=255,
    ) {
        let (pair, public) = par(7);
        let sig = firma(&pair, &t, &sums);
        let mut cambiada = sums.clone();
        let i = pos.index(cambiada.len());
        cambiada[i] ^= xor;
        es_firma_invalida(verify_sums(&t, &cambiada, &sig, &[&public]))?;
    }

    #[test]
    fn verify_sums_rechaza_la_lista_con_bytes_de_mas_o_de_menos(
        t in tag(),
        sums in prop::collection::vec(any::<u8>(), 1..100),
        extra in any::<u8>(),
    ) {
        let (pair, public) = par(7);
        let sig = firma(&pair, &t, &sums);
        let mut mas = sums.clone();
        mas.push(extra);
        es_firma_invalida(verify_sums(&t, &mas, &sig, &[&public]))?;
        es_firma_invalida(verify_sums(&t, &sums[..sums.len() - 1], &sig, &[&public]))?;
    }

    #[test]
    fn verify_sums_rechaza_otro_tag(
        t in tag(),
        otro in tag(),
        sums in prop::collection::vec(any::<u8>(), 0..100),
    ) {
        prop_assume!(t != otro);
        let (pair, public) = par(7);
        let sig = firma(&pair, &t, &sums);
        es_firma_invalida(verify_sums(&otro, &sums, &sig, &[&public]))?;
    }

    #[test]
    fn verify_sums_rechaza_una_clave_que_no_es_la_de_la_lista(
        t in tag(),
        sums in prop::collection::vec(any::<u8>(), 0..100),
        semilla in 8u8..=255,
        basura in prop::collection::vec("[A-Za-z0-9+/=]{0,60}", 0..3),
    ) {
        let (pair, _) = par(semilla);
        let (_, publica) = par(7);
        let sig = firma(&pair, &t, &sums);
        let mut claves: Vec<&str> = vec![&publica];
        claves.extend(basura.iter().map(String::as_str));
        es_firma_invalida(verify_sums(&t, &sums, &sig, &claves))?;
        es_firma_invalida(verify_sums(&t, &sums, &sig, &[]))?;
    }

    #[test]
    fn verify_sums_rechaza_un_byte_cambiado_de_la_firma(
        t in tag(),
        sums in prop::collection::vec(any::<u8>(), 0..100),
        pos in 0..64usize,
        xor in 1u8..=255,
    ) {
        let (pair, public) = par(7);
        let mut bytes = STANDARD.decode(firma(&pair, &t, &sums)).unwrap();
        bytes[pos] ^= xor;
        es_firma_invalida(verify_sums(&t, &sums, &STANDARD.encode(bytes), &[&public]))?;
    }

    #[test]
    fn verify_sums_sin_firma_o_con_firma_corta_se_rechaza(
        t in tag(),
        sums in prop::collection::vec(any::<u8>(), 0..100),
        firma_falsa in prop_oneof![
            Just(String::new()),
            "(?s).{0,100}",
            prop::collection::vec(any::<u8>(), 0..80).prop_map(|b| STANDARD.encode(b)),
        ],
    ) {
        let (_, public) = par(7);
        // A random 64-byte signature almost never validates; what must not happen is a panic or
        // an acceptance without a signature.
        let (pair, _) = par(7);
        prop_assume!(firma_falsa.trim() != firma(&pair, &t, &sums));
        es_firma_invalida(verify_sums(&t, &sums, &firma_falsa, &[&public]))?;
    }

    #[test]
    fn parse_progress_line_con_cualquier_linea_no_entra_en_panico(
        linea in prop_oneof![
            any::<String>(),
            "\\{\"(fraction|message|error)\": ?.{0,30}\\}",
            "\\{\"fraction\": ?[-0-9.eE+]{0,12}\\}",
        ],
    ) {
        if let PrepareLine::Fraction(f) = parse_progress_line(&linea) {
            prop_assert!((0.0..=1.0).contains(&f), "{f}");
        }
    }

    #[test]
    fn la_fraccion_queda_acotada_entre_0_y_1(f in any::<f64>()) {
        let linea = serde_json::json!({ "fraction": f }).to_string();
        match parse_progress_line(&linea) {
            PrepareLine::Fraction(x) => {
                prop_assert!((0.0..=1.0).contains(&x), "{f} -> {x}");
                if (0.0..=1.0).contains(&f) {
                    // serde_json without `float_roundtrip` can get the last bit wrong.
                    prop_assert!((x - f).abs() <= f.abs() * 1e-12, "{f} -> {x}");
                }
            }
            // NaN and infinity are not JSON: they arrive as `null`.
            PrepareLine::Other => prop_assert!(!f.is_finite()),
            otro => prop_assert!(false, "{otro:?}"),
        }
    }
}
