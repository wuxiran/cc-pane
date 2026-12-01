package com.ccpanes.core

import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerializationException
import kotlinx.serialization.descriptors.SerialDescriptor
import kotlinx.serialization.descriptors.buildClassSerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonDecoder
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.intOrNull

/**
 * 全工程共用的 JSON 配置：忽略未知字段、可空字段可缺失、编码时省略 null
 * （与 Swift `Decodable` 的可选字段 / `JSONEncoder` 的 `encodeIfPresent` 同口径）。
 */
val CoreJson: Json = Json {
    ignoreUnknownKeys = true
    explicitNulls = false
    coerceInputValues = true
}

// 宽松取值（对应 Swift 的 `try? c.decodeIfPresent(T.self, …)`）：类型不符一律当缺失，不抛错。

internal fun JsonObject.str(key: String): String? =
    (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.content

internal fun JsonObject.bool(key: String): Boolean? =
    (this[key] as? JsonPrimitive)?.takeIf { !it.isString }?.booleanOrNull

internal fun JsonObject.int(key: String): Int? =
    (this[key] as? JsonPrimitive)?.takeIf { !it.isString }?.intOrNull

internal fun JsonObject.obj(key: String): JsonObject? = this[key] as? JsonObject

internal fun JsonObject.array(key: String): JsonArray? = this[key] as? JsonArray

/** `[Double]`：任一元素不是数字则整体当缺失。 */
internal fun JsonObject.doubles(key: String): List<Double>? {
    val items = array(key) ?: return null
    return items.map { (it as? JsonPrimitive)?.takeIf { p -> !p.isString }?.doubleOrNull ?: return null }
}

/** 解码数组时跳过坏元素（服务端字段演进不应让整份快照解析失败）。对应 Swift `LossyArray`。 */
internal fun <T : Any> JsonArray.lossy(parse: (JsonElement) -> T?): List<T> =
    mapNotNull { runCatching { parse(it) }.getOrNull() }

/** 只解码、经 [JsonElement] 手写解析的序列化器（字段全部可缺失的宽松模型用）。 */
internal open class JsonParsingSerializer<T>(
    private val serialName: String,
    private val parse: (JsonElement) -> T,
) : KSerializer<T> {
    override val descriptor: SerialDescriptor = buildClassSerialDescriptor(serialName)

    override fun deserialize(decoder: Decoder): T {
        val input = decoder as? JsonDecoder ?: throw SerializationException("$serialName 只支持 JSON")
        return parse(input.decodeJsonElement())
    }

    override fun serialize(encoder: Encoder, value: T): Unit =
        throw SerializationException("$serialName 只支持解码")
}

fun nonEmpty(s: String?): String? = if (s.isNullOrEmpty()) null else s
