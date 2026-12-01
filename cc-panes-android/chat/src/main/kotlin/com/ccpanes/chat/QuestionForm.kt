package com.ccpanes.chat

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonPrimitive

/**
 * ACP `elicitation/create` 表单（mode=form + requestedSchema）的移动端子集。
 * 与桌面 questionSchema.ts 同口径：只有声明的 properties 成为控件；
 * 看不懂的字段标 unsupported，此时只允许「跳过 / 取消」，不替用户乱答。
 */
data class QuestionForm(val fields: List<Field>, val unsupported: Boolean) {
    data class Choice(val value: String, val title: String, val description: String? = null)

    enum class FieldType(val rawValue: String) {
        Text("string"), Number("number"), Integer("integer"), Bool("boolean"), Multi("array");

        companion object {
            fun of(raw: String?): FieldType? = entries.firstOrNull { it.rawValue == raw }
        }
    }

    data class Field(
        val id: String,
        val title: String,
        val description: String?,
        val type: FieldType,
        val required: Boolean,
        val choices: List<Choice>,
        val defaultValue: JsonElement?,
    )

    /** 草稿 → 提交内容；必填缺失或数字非法时返回 null（提交按钮置灰）。 */
    fun content(draft: Map<String, JsonElement>): Map<String, JsonElement>? {
        val out = LinkedHashMap<String, JsonElement>()
        for (field in fields) {
            val value = draft[field.id] ?: field.defaultValue
            if (value == null || isEmpty(value)) {
                if (field.required) return null
                continue
            }
            when (field.type) {
                FieldType.Number, FieldType.Integer -> {
                    val text = value.string ?: value.number?.toString() ?: return null
                    val n = text.trim().toDoubleOrNull()?.takeIf { it.isFinite() } ?: return null
                    if (field.type == FieldType.Integer && Math.rint(n) != n) return null
                    out[field.id] = jsonNumber(n)
                }
                else -> out[field.id] = value
            }
        }
        return out
    }

    companion object {
        fun parse(mode: String?, schema: JsonElement?): QuestionForm {
            val props = schema["properties"].obj
            if (mode != "form" || props == null) return QuestionForm(fields = emptyList(), unsupported = true)
            val required = (schema["required"].array ?: emptyList()).mapNotNull { it.string }.toSet()
            var unsupported = false
            // JSON object 无序；按 key 排序得到稳定顺序（schema 未声明顺序）。
            val fields = props.keys.sorted().mapNotNull { key ->
                parseField(id = key, schema = props.getValue(key), required = key in required)
                    .also { if (it == null) unsupported = true }
            }
            return QuestionForm(fields = fields, unsupported = unsupported)
        }

        private fun parseField(id: String, schema: JsonElement, required: Boolean): Field? {
            val type = FieldType.of(schema["type"].string) ?: return null
            val source = if (type == FieldType.Multi) schema["items"] else schema
            val choices = parseChoices(source)
            if (type == FieldType.Multi && choices.isEmpty()) return null
            return Field(
                id = id, title = schema["title"].string ?: id, description = schema["description"].string,
                type = type, required = required, choices = choices, defaultValue = schema["default"],
            )
        }

        private fun parseChoices(schema: JsonElement?): List<Choice> {
            val variants = (schema["oneOf"] ?: schema["anyOf"]).array
            if (variants != null) {
                return variants.mapNotNull { v ->
                    val value = v["const"].string ?: return@mapNotNull null
                    Choice(value = value, title = v["title"].string ?: value, description = v["description"].string)
                }
            }
            return (schema["enum"].array ?: emptyList()).mapNotNull { it.string }.map { Choice(value = it, title = it) }
        }

        private fun isEmpty(value: JsonElement): Boolean = when {
            value is JsonNull -> true
            value is JsonPrimitive && value.isString -> value.content.isBlank()
            value is JsonArray -> value.isEmpty()
            else -> false
        }
    }
}
