//! Errores de Xbox Live devueltos por el flujo SISU de `minecraft-auth`.

/// Explicación de los XErr conocidos (minecraft.wiki, «Microsoft authentication»).
pub fn xerr_message(xerr: u64) -> &'static str {
    match xerr {
        2148916227 => "the account is blocked on Xbox",
        2148916233 => "the account has no Xbox profile; create one by signing in once at xbox.com",
        2148916235 => "Xbox Live is not available in the account's country",
        2148916236 | 2148916237 => "the account needs adult verification at xbox.com",
        2148916238 => "child account: an adult must add it to a Microsoft family",
        _ => "Xbox Live error",
    }
}
