package com.ccpanes.contacts

/** Bot 头像取色的纯逻辑（界面在 BotDetailView.kt 的 `BotAvatar`）。 */
object BotAvatarStyle {
    /** 没有 `color` 时的备选色数量（橙 / 青 / 靛 / 粉 / 蓝 / 紫 / 薄荷 / 棕）。 */
    const val PALETTE_SIZE = 8

    /** `#rgb` / `#rrggbb` → `0xRRGGBB`；其他 CSS 写法返回 null。 */
    fun parseCssColor(css: String): Int? {
        var hex = css.trimWhitespaces()
        if (!hex.startsWith("#")) return null
        hex = hex.drop(1)
        if (hex.length == 3) hex = hex.map { "$it$it" }.joinToString("")
        if (hex.length != 6 || !hex.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }) return null
        return hex.toInt(16)
    }

    /** 按 botId 稳定取色（与 iOS 同一算法：按 Unicode 码点 `h*31+v` 取低 16 位）。 */
    fun paletteIndex(botId: String, count: Int = PALETTE_SIZE): Int {
        var hash = 0
        botId.codePoints().forEach { hash = (hash * 31 + it) and 0xFFFF }
        return hash % count
    }
}
