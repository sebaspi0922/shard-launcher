//! Skins: lecturas del perfil, resultados de aplicar skin o capa, texturas y
//! huella del visor, con las respuestas llegando en cualquier orden.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use proptest::prelude::*;
use shard_ui::skin::SkinTexture;
use shard_ui::skins::{CapeRef, Profile, SkinRef};
use shard_ui::{LoadState, SkinsState};
use slint::{ComponentHandle, Model};

use crate::comun::{self, Req};

fn profile(tag: &str) -> Profile {
    Profile {
        skins: vec![SkinRef {
            url: format!("http://tex/s-{tag}"),
            slim: false,
            active: true,
        }],
        capes: ["c1", "c2"]
            .iter()
            .map(|id| CapeRef {
                id: (*id).into(),
                url: format!("http://tex/{id}-{tag}"),
                alias: Some(tag.into()),
                active: false,
            })
            .collect(),
    }
}

// --- Respuestas viejas no pisan al perfil, a «ocupado» ni a otra cuenta ------

#[derive(Debug, Clone)]
enum Op {
    /// Cambia la cuenta activa (módulo las cuentas).
    Switch(u8),
    Retry,
    Apply,
    Reset,
    /// Elige capa: 0 = sin capa, 1 y 2 las del perfil.
    Cape(u8),
    /// Contesta una petición en vuelo (módulo las que hay); `true` = bien.
    Deliver(u8, bool),
    /// Contesta la última escritura pedida (la lectura que sigue en vuelo
    /// llega después); `true` = bien.
    Write(bool),
}

/// Por rondas (unas acciones y después respuestas): así llegan tarde.
fn ops() -> impl Strategy<Value = Vec<Op>> {
    let actions = prop_oneof![
        2 => (0..3u8).prop_map(Op::Switch),
        4 => Just(Op::Retry),
        4 => Just(Op::Apply),
        1 => Just(Op::Reset),
        5 => (0..3u8).prop_map(Op::Cape),
    ];
    let answers = prop_oneof![
        3 => (any::<u8>(), prop_oneof![6 => Just(true), 1 => Just(false)])
            .prop_map(|(i, ok)| Op::Deliver(i, ok)),
        3 => any::<bool>().prop_map(Op::Write),
    ];
    comun::rounds(actions, answers)
}

#[derive(Debug, Clone, PartialEq)]
enum Shown {
    Loading,
    Failed,
    Tag(String),
}

#[derive(Debug, Clone)]
enum Pending {
    Read {
        id: u64,
        account: String,
        seq: u64,
    },
    /// Aplicar o restablecer (`cape == false`) o poner capa, de una visita a la cuenta.
    Write {
        account: String,
        turn: u64,
        visit: u64,
        cape: bool,
        reset: bool,
    },
}

/// Para toda mezcla de acciones y respuestas en cualquier orden:
/// - lo mostrado es el resultado de la última lectura pedida (si no la
///   adelantó un resultado de aplicar o de capa que llegó después de pedirla);
/// - una respuesta de otra cuenta no cambia nada;
/// - «ocupado» solo está encendido mientras la cuenta activa tiene su
///   operación en vuelo.
pub fn respuestas_viejas() {
    let ids = ["a1", "a2", "a3"];
    let caso = |ops: Vec<Op>| -> Result<(), TestCaseError> {
        let a = comun::app(&ids);
        let st = a.ui.global::<SkinsState>();
        let (mut active, mut visit, mut clock) = (0usize, 0u64, 1u64);
        let (mut shown, mut busy, mut cape_busy) = (Shown::Loading, false, false);
        let (mut next_read, mut latest_read, mut last_accept) = (0u64, 0u64, 0u64);
        let mut issued: HashMap<u64, u64> = HashMap::new();
        let mut pending: Vec<Pending> = Vec::new();
        let mut tags = 0u64;
        // Lo pedido al abrir (la lista y el perfil de la primera cuenta).
        let mut drain = |a: &comun::App,
                         clock: u64,
                         visit: u64,
                         shown: &mut Shown,
                         latest_read: &mut u64,
                         pending: &mut Vec<Pending>,
                         issued: &mut HashMap<u64, u64>,
                         writes: &mut Vec<(bool, bool)>| {
            for r in a.rec.take() {
                match r {
                    Req::Profile { account, seq } => {
                        next_read += 1;
                        issued.insert(next_read, clock);
                        *latest_read = next_read;
                        *shown = Shown::Loading;
                        pending.push(Pending::Read {
                            id: next_read,
                            account,
                            seq,
                        });
                    }
                    Req::Apply { account, turn } => {
                        pending.push(Pending::Write {
                            account,
                            turn,
                            visit,
                            cape: false,
                            reset: false,
                        });
                        writes.push((false, false));
                    }
                    Req::Reset { account, turn } => {
                        pending.push(Pending::Write {
                            account,
                            turn,
                            visit,
                            cape: false,
                            reset: true,
                        });
                        writes.push((false, true));
                    }
                    Req::Cape { account, turn, .. } => {
                        pending.push(Pending::Write {
                            account,
                            turn,
                            visit,
                            cape: true,
                            reset: false,
                        });
                        writes.push((true, false));
                    }
                    _ => {}
                }
            }
        };
        let mut writes = Vec::new();
        drain(
            &a,
            clock,
            visit,
            &mut shown,
            &mut latest_read,
            &mut pending,
            &mut issued,
            &mut writes,
        );
        for op in ops {
            clock += 1;
            match op {
                Op::Switch(k) => {
                    let k = k as usize % ids.len();
                    a.acc.set_accounts(Ok(comun::accounts(&ids, k)));
                    if k != active {
                        active = k;
                        visit += 1;
                        (busy, cape_busy) = (false, false);
                    }
                }
                Op::Retry => st.invoke_retry(),
                Op::Apply if st.get_state() == LoadState::Ready && !st.get_busy() => {
                    st.invoke_slim_changed(!st.get_slim());
                    if st.get_can_apply() {
                        st.invoke_apply();
                    }
                }
                Op::Reset if st.get_state() == LoadState::Ready && !st.get_busy() => {
                    st.invoke_reset()
                }
                Op::Cape(c) if st.get_state() == LoadState::Ready && !st.get_cape_busy() => st
                    .invoke_cape(if c == 0 {
                        "".into()
                    } else {
                        format!("c{c}").into()
                    }),
                Op::Apply | Op::Reset | Op::Cape(_) => {}
                Op::Deliver(..) | Op::Write(_) => {
                    let (at, ok) = match op {
                        Op::Deliver(i, ok) if !pending.is_empty() => {
                            (i as usize % pending.len(), ok)
                        }
                        Op::Write(ok) => {
                            match pending
                                .iter()
                                .rposition(|p| matches!(p, Pending::Write { .. }))
                            {
                                Some(at) => (at, ok),
                                None => continue,
                            }
                        }
                        _ => continue,
                    };
                    let item = pending.remove(at);
                    tags += 1;
                    let tag = format!("p{tags}");
                    let result = if ok {
                        Ok(profile(&tag))
                    } else {
                        Err(comun::failure("network"))
                    };
                    match item {
                        Pending::Read { id, account, seq } => {
                            a.skins.set_profile(&account, seq, result);
                            let valid = account == ids[active]
                                && id == latest_read
                                && issued[&id] > last_accept;
                            if valid {
                                shown = if ok { Shown::Tag(tag) } else { Shown::Failed };
                            }
                        }
                        Pending::Write {
                            account,
                            turn,
                            visit: v,
                            cape,
                            reset,
                        } => {
                            if cape {
                                a.skins.cape_done(&account, turn, result);
                            } else {
                                a.skins.changed(&account, turn, reset, result);
                            }
                            // Solo vale el de la visita actual a la cuenta: el de una
                            // visita anterior no apaga «ocupado» ni pisa el perfil (#235).
                            if account == ids[active] && v == visit {
                                if cape {
                                    cape_busy = false;
                                } else {
                                    busy = false;
                                }
                                if ok {
                                    shown = Shown::Tag(tag);
                                    last_accept = clock;
                                }
                            }
                        }
                    }
                }
            }
            let mut writes = Vec::new();
            drain(
                &a,
                clock,
                visit,
                &mut shown,
                &mut latest_read,
                &mut pending,
                &mut issued,
                &mut writes,
            );
            for (cape, _) in writes {
                if cape {
                    cape_busy = true;
                } else {
                    busy = true;
                }
            }
            let (want_state, want_tag) = match &shown {
                Shown::Loading => (LoadState::Loading, None),
                Shown::Failed => (LoadState::Failed, None),
                Shown::Tag(t) => (LoadState::Ready, Some(t.clone())),
            };
            prop_assert_eq!(st.get_state(), want_state, "estado tras {:?}", op);
            if let Some(t) = want_tag {
                let capes = st.get_capes();
                let label = capes.row_data(1).map(|c| c.label.to_string());
                prop_assert_eq!(label, Some(t), "perfil mostrado tras {:?}", op);
            }
            prop_assert_eq!(
                (st.get_busy(), st.get_cape_busy()),
                (busy, cape_busy),
                "ocupado tras {:?}",
                op
            );
        }
        Ok(())
    };
    // B007: la escritura de la cuenta anterior llega después de cambiar de
    // cuenta y de que la nueva pida la suya; antes apagaba «ocupado». Hacen
    // falta 4 rondas en un orden concreto y el generador casi nunca lo junta,
    // así que este caso va fijo antes de los aleatorios.
    let b007 = vec![
        Op::Deliver(0, true),
        Op::Apply,
        Op::Switch(1),
        Op::Deliver(1, true),
        Op::Apply,
        Op::Deliver(0, true),
        Op::Retry,
    ];
    // #235: A → B → A con una escritura en vuelo de la primera visita y otra
    // de la segunda; la primera llega después.
    let visita_vieja = |escribir: Op| {
        vec![
            Op::Deliver(0, true),
            escribir.clone(),
            Op::Switch(1),
            Op::Switch(0),
            Op::Deliver(2, true),
            escribir,
            Op::Deliver(0, true),
        ]
    };
    for fijo in [b007, visita_vieja(Op::Apply), visita_vieja(Op::Cape(1))] {
        if let Err(e) = caso(fijo.clone()) {
            panic!("{e}\nentrada: {fijo:#?}");
        }
    }
    comun::run(300, ops(), caso);
}

// --- Una textura que falló se vuelve a pedir ---------------------------------

#[derive(Debug, Clone)]
enum TexOp {
    /// Llega un perfil con esa skin y esas capas (índices en el conjunto de URL).
    Profile(u8, u8),
    /// Llega (`true`) o falla la textura en vuelo `i`.
    Deliver(u8, bool),
}

fn tex_op() -> impl Strategy<Value = TexOp> {
    prop_oneof![
        4 => (0..6u8, any::<u8>()).prop_map(|(s, m)| TexOp::Profile(s, m)),
        6 => (any::<u8>(), prop_oneof![2 => Just(true), 3 => Just(false)]).prop_map(|(i, ok)| TexOp::Deliver(i, ok)),
    ]
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tex {
    Loading,
    Ready,
    Missing,
}

/// Para toda secuencia de perfiles y texturas que llegan o fallan: cada perfil
/// pide exactamente las texturas que no están listas ni en camino (las que
/// fallaron se vuelven a pedir), una sola vez cada una.
pub fn texturas_que_fallaron() {
    comun::run(64, prop::collection::vec(tex_op(), 1..40), |ops| {
        let a = comun::app(&["a1"]);
        a.rec.take();
        let url = |i: usize| format!("http://tex/u{i}");
        let mut state: HashMap<String, Tex> = HashMap::new();
        for op in ops {
            match op {
                TexOp::Profile(skin, mask) => {
                    let skin = skin as usize;
                    // Capas con URL distintas entre sí y de la skin.
                    let capes: Vec<usize> = (0..6)
                        .filter(|i| *i != skin && mask & (1 << i) != 0)
                        .take(3)
                        .collect();
                    let p = Profile {
                        skins: vec![SkinRef {
                            url: url(skin),
                            slim: false,
                            active: true,
                        }],
                        capes: capes
                            .iter()
                            .map(|i| CapeRef {
                                id: format!("c{i}"),
                                url: url(*i),
                                alias: None,
                                active: false,
                            })
                            .collect(),
                    };
                    let mut want: Vec<String> =
                        std::iter::once(skin).chain(capes).map(url).collect();
                    want.retain(|u| matches!(state.get(u), None | Some(Tex::Missing)));
                    want.sort();
                    a.skins.set_profile("a1", a.skins.profile_seq(), Ok(p));
                    let mut asked: Vec<String> = a
                        .rec
                        .take()
                        .into_iter()
                        .filter_map(|r| {
                            if let Req::Texture(u) = r {
                                Some(u)
                            } else {
                                None
                            }
                        })
                        .collect();
                    asked.sort();
                    prop_assert_eq!(
                        &asked,
                        &want,
                        "texturas pedidas por el perfil (estado {:?})",
                        state
                    );
                    for u in want {
                        state.insert(u, Tex::Loading);
                    }
                }
                TexOp::Deliver(i, ok) => {
                    let mut loading: Vec<String> = state
                        .iter()
                        .filter(|(_, t)| **t == Tex::Loading)
                        .map(|(u, _)| u.clone())
                        .collect();
                    loading.sort();
                    if loading.is_empty() {
                        continue;
                    }
                    let u = loading[i as usize % loading.len()].clone();
                    a.skins.texture_loaded(&u, ok.then(|| solid(1, 64, 64)));
                    state.insert(u, if ok { Tex::Ready } else { Tex::Missing });
                }
            }
        }
        Ok(())
    });
}

fn solid(v: u32, w: u32, h: u32) -> SkinTexture {
    SkinTexture {
        width: w,
        height: h,
        argb: vec![0xFF00_0000 | (v * 0x0003_1337) & 0xFF_FFFF; (w * h) as usize],
    }
}

// --- La huella del visor cambia con lo que se pinta ---------------------------

#[derive(Debug, Clone)]
enum ViewOp {
    /// Llega otra textura para la skin.
    Skin(u8),
    /// Llega otra textura para la capa 1 o la 2.
    Cape(bool, u8),
    Slim(bool),
    /// Una operación pone la capa 0 (ninguna), 1 o 2.
    ActiveCape(u8),
    /// PNG elegido de un archivo y su textura.
    Preview(u8),
    ClearPreview,
    /// «Archivo» (`false`) o «URL» (`true`).
    FromUrl(bool),
}

fn view_op() -> impl Strategy<Value = ViewOp> {
    prop_oneof![
        3 => (0..4u8).prop_map(ViewOp::Skin),
        3 => (any::<bool>(), 0..4u8).prop_map(|(c, v)| ViewOp::Cape(c, v)),
        3 => any::<bool>().prop_map(ViewOp::Slim),
        3 => (0..3u8).prop_map(ViewOp::ActiveCape),
        2 => (0..4u8).prop_map(ViewOp::Preview),
        1 => Just(ViewOp::ClearPreview),
        1 => any::<bool>().prop_map(ViewOp::FromUrl),
    ]
}

fn fingerprint(t: &SkinTexture) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    t.argb.hash(&mut h);
    h.finish()
}

/// Para toda secuencia de cambios en lo que pinta el visor (textura de la skin
/// o de la capa, capa puesta, modelo, vista previa de un PNG o sustituida por
/// la URL), la «revisión» que ve Slint cambia siempre que cambia la imagen
/// que habría que pintar: si no, el visor se queda con la imagen vieja.
pub fn huella_del_visor() {
    comun::run(48, prop::collection::vec(view_op(), 1..40), |ops| {
        let a = comun::app(&["a1"]);
        let st = a.ui.global::<SkinsState>();
        let with_active = |sel: u8| {
            let mut p = Profile {
                skins: vec![SkinRef {
                    url: "http://tex/s".into(),
                    slim: false,
                    active: true,
                }],
                capes: ["c1", "c2"]
                    .iter()
                    .map(|id| CapeRef {
                        id: (*id).into(),
                        url: format!("http://tex/{id}"),
                        alias: None,
                        active: false,
                    })
                    .collect(),
            };
            if sel > 0 {
                p.capes[sel as usize - 1].active = true;
            }
            p
        };
        a.skins
            .set_profile("a1", a.skins.profile_seq(), Ok(with_active(1)));
        a.skins
            .texture_loaded("http://tex/s", Some(solid(1, 64, 64)));
        a.skins
            .texture_loaded("http://tex/c1", Some(solid(2, 64, 32)));
        a.skins
            .texture_loaded("http://tex/c2", Some(solid(3, 64, 32)));
        let paint = |a: &comun::App| {
            let m = a.skins.model.borrow();
            (
                m.shown().map(|t| fingerprint(&t)),
                m.cape_tex().map(|t| fingerprint(&t)),
                m.slim(),
            )
        };
        let (mut before, mut rev_before) = (paint(&a), st.get_revision());
        for op in ops {
            match op {
                ViewOp::Skin(v) => a
                    .skins
                    .texture_loaded("http://tex/s", Some(solid(10 + v as u32, 64, 64))),
                ViewOp::Cape(second, v) => a.skins.texture_loaded(
                    if second {
                        "http://tex/c2"
                    } else {
                        "http://tex/c1"
                    },
                    Some(solid(20 + v as u32, 64, 32)),
                ),
                ViewOp::Slim(b) => st.invoke_slim_changed(b),
                ViewOp::ActiveCape(sel) => {
                    a.skins
                        .cape_done("a1", a.skins.cape_turn(), Ok(with_active(sel)))
                }
                ViewOp::Preview(v) => {
                    st.invoke_source_changed(false);
                    a.skins.file_picked(Some("/tmp/skin.png".into()));
                    a.skins
                        .local_loaded("/tmp/skin.png", Some(solid(30 + v as u32, 64, 64)));
                }
                ViewOp::ClearPreview => st.invoke_clear_file(),
                ViewOp::FromUrl(b) => st.invoke_source_changed(b),
            }
            let (now, rev) = (paint(&a), st.get_revision());
            if now != before {
                prop_assert_ne!(
                    rev,
                    rev_before,
                    "cambió lo que se pinta ({:?} -> {:?}) tras {:?} y la revisión es la misma",
                    before,
                    now,
                    op
                );
            }
            (before, rev_before) = (now, rev);
        }
        Ok(())
    });
}
