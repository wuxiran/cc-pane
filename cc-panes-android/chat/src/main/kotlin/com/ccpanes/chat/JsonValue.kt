package com.ccpanes.chat

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.doubleOrNull

// 任意 JSON 值（iOS 的 `JSONValue`）= kotlinx.serialization 的 `JsonElement`。
// ACP `session/update` 的 params 由服务端原样透传，变体会随协议演进，所以 payload 不建死类型：
// 按需取字段，未知形状仍可保留与回显。这里是与 Swift 版同名的宽松取值（类型不符 = null，不抛错）。

/** 取对象字段；接收者不是对象 / 没有这个键时为 null。可链式：`raw["modes"]["currentModeId"].string`。 */
operator fun JsonElement?.get(key: String): JsonElement? = (this as? JsonObject)?.let { (it as Map<String, JsonElement>)[key] }

val JsonElement?.string: String?
    get() = (this as? JsonPrimitive)?.takeIf { it.isString }?.content

val JsonElement?.number: Double?
    get() = (this as? JsonPrimitive)?.takeIf { !it.isString && it !is JsonNull }?.doubleOrNull

/** 数字截断成整数（同 Swift `Int(double)`）。 */
val JsonElement?.int: Int?
    get() = number?.takeIf { it.isFinite() }?.toInt()

val JsonElement?.bool: Boolean?
    get() = (this as? JsonPrimitive)?.takeIf { !it.isString && it !is JsonNull }?.booleanOrNull

val JsonElement?.array: List<JsonElement>?
    get() = this as? JsonArray

val JsonElement?.obj: JsonObject?
    get() = this as? JsonObject

/** 缺失或 JSON null。 */
val JsonElement?.isNull: Boolean
    get() = this == null || this is JsonNull

/** 紧凑 JSON 文本，键按字典序（工具卡 rawInput 展示 / 调试）。 */
val JsonElement.compactText: String
    get() = sortedKeys(this).toString()

private fun sortedKeys(value: JsonElement): JsonElement = when (value) {
    is JsonObject -> JsonObject(value.toSortedMap().mapValues { sortedKeys(it.value) })
    is JsonArray -> JsonArray(value.map(::sortedKeys))
    else -> value
}

/**
 * 字面量 → [JsonElement]（测试 / mock 用）：`Map`、`List`、`String`、数字、`Boolean`、null，
 * 已经是 [JsonElement] 的原样返回。整数值保持整数形态（`3` 不写成 `3.0`）。
 */
fun jsonOf(value: Any?): JsonElement = when (value) {
    null -> JsonNull
    is JsonElement -> value
    is Boolean -> JsonPrimitive(value)
    is Int -> JsonPrimitive(value)
    is Long -> JsonPrimitive(value)
    is Number -> jsonNumber(value.toDouble())
    is String -> JsonPrimitive(value)
    is Map<*, *> -> JsonObject(value.entries.associate { (k, v) -> k.toString() to jsonOf(v) })
    is Iterable<*> -> JsonArray(value.map(::jsonOf))
    is Array<*> -> JsonArray(value.map(::jsonOf))
    else -> JsonNull
}

/** 数字 → JSON：整数值写成整数（服务端的 integer 字段不接受 `3.0`）。 */
fun jsonNumber(value: Double): JsonPrimitive =
    if (value.isFinite() && value == Math.rint(value) && Math.abs(value) < 9.0e15) JsonPrimitive(value.toLong())
    else JsonPrimitive(value)

/** 解析 JSON 文本；坏文本为 null。 */
fun parseJson(text: String): JsonElement? = runCatching { Json.parseToJsonElement(text) }.getOrNull()
