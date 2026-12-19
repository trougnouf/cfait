// SPDX-License-Identifier: GPL-3.0-or-later
// Shared Compose UI components and syntax highlighting logic.
// File: ./android/app/src/main/java/com/trougnouf/cfait/ui/Shared.kt
package com.trougnouf.cfait.ui

import android.content.Context
import android.app.Activity
import android.content.ContextWrapper
import android.content.Intent
import android.location.Location
import android.location.LocationListener
import android.location.LocationManager
import android.os.Build
import android.os.Bundle
import android.os.Looper
import android.util.LruCache
import androidx.compose.foundation.clickable
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedCard
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.unit.dp
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.background
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.OutputTransformation
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.then
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.sp
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.runtime.Immutable
import com.trougnouf.cfait.R
import com.trougnouf.cfait.core.CfaitMobile
import com.trougnouf.cfait.core.MobileResolvedDependency
import com.trougnouf.cfait.core.MobileSuggestion
import com.trougnouf.cfait.core.MobileSyntaxToken
import com.trougnouf.cfait.core.MobileSyntaxType
import com.trougnouf.cfait.core.MobileTaskSummary
import com.trougnouf.cfait.workers.NotificationActionWorker
import androidx.compose.ui.text.TextRange
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import java.time.Instant
import java.time.OffsetDateTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.coroutines.resume

val NerdFont = FontFamily(Font(R.font.symbols_nerd_font))

@Immutable
data class StableTaskSummary(val task: MobileTaskSummary)

fun appendHighlighted(
    builder: AnnotatedString.Builder,
    text: String,
    highlightRegex: Regex?,
    highlightColor: Color
) {
    if (highlightRegex == null) {
        builder.append(text)
        return
    }
    var lastMatchEnd = 0
    highlightRegex.findAll(text).forEach { matchResult ->
        if (matchResult.range.first > lastMatchEnd) {
            builder.append(text.substring(lastMatchEnd, matchResult.range.first))
        }
        builder.pushStyle(SpanStyle(color = highlightColor, fontWeight = FontWeight.Bold, background = Color.Black.copy(alpha = 0.2f)))
        builder.append(matchResult.value)
        builder.pop()
        lastMatchEnd = matchResult.range.last + 1
    }
    if (lastMatchEnd < text.length) {
        builder.append(text.substring(lastMatchEnd))
    }
}

fun parseInlineMarkdown(
    textStr: String,
    baseColor: Color,
    isStrikethrough: Boolean,
    highlightRegex: Regex? = null,
    highlightColor: Color = Color.Unspecified,
    onWikiLink: ((String) -> Unit)? = null
): AnnotatedString {
    val builder = AnnotatedString.Builder()
    val baseDecoration = if (isStrikethrough) TextDecoration.LineThrough else null

    // FAST PATH: Skip expensive parsing if no markdown trigger characters are present.
    if (!textStr.contains('[') && !textStr.contains('*') && !textStr.contains('_') && !textStr.contains('~') && !textStr.contains('`') && !textStr.contains("http")) {
        builder.pushStyle(SpanStyle(color = baseColor, textDecoration = baseDecoration))
        appendHighlighted(builder, textStr, highlightRegex, highlightColor)
        builder.pop()
        return builder.toAnnotatedString()
    }

    var currentIdx = 0
    while (currentIdx < textStr.length) {
        val remaining = textStr.substring(currentIdx)

        val markers = listOf(
            Triple("<!-- uid:", "-->", 9),
            Triple("**", "**", 2),
            Triple("__", "__", 2),
            Triple("~~", "~~", 2),
            Triple("*", "*", 1),
            Triple("_", "_", 1),
            Triple("`", "`", 1)
        )

        var bestMatch: Triple<Int, Int, String>? = null
        var matchLen = 0
        var endLen = 0

        for ((startMarker, endMarker, sLen) in markers) {
            val startPos = remaining.indexOf(startMarker)
            if (startPos != -1) {
                val endPos = remaining.indexOf(endMarker, startPos + sLen)
                if (endPos != -1) {
                    val absStart = currentIdx + startPos
                    val eLen = endMarker.length
                    val absEnd = currentIdx + endPos + eLen
                    if (bestMatch == null || absStart < bestMatch.first) {
                        bestMatch = Triple(absStart, absEnd, startMarker)
                        matchLen = sLen
                        endLen = eLen
                    }
                }
            }
        }

        var searchIdx = 0
        while (true) {
            val startPos = remaining.indexOf('[', searchIdx)
            if (startPos == -1) break
            if (remaining.startsWith("[[", startPos)) {
                searchIdx = startPos + 2
                continue
            }
            val midPos = remaining.indexOf("](", startPos)
            if (midPos != -1) {
                val endPos = remaining.indexOf(')', midPos)
                if (endPos != -1) {
                    val absStart = currentIdx + startPos
                    val absEnd = currentIdx + endPos + 1
                    if (bestMatch == null || absStart < bestMatch.first) {
                        bestMatch = Triple(absStart, absEnd, "[]()")
                        matchLen = 0
                        endLen = 0
                    }
                    break
                }
            }
            searchIdx = startPos + 1
        }

        searchIdx = 0
        while (true) {
            val startPos = remaining.indexOf("[[", searchIdx)
            if (startPos == -1) break
            val endPos = remaining.indexOf("]]", startPos + 2)
            if (endPos != -1) {
                val absStart = currentIdx + startPos
                val absEnd = currentIdx + endPos + 2
                if (bestMatch == null || absStart < bestMatch.first) {
                    bestMatch = Triple(absStart, absEnd, "[[")
                    matchLen = 2
                    endLen = 2
                }
                break
            }
            searchIdx = startPos + 2
        }

        val schemePos = remaining.indexOf("://")
        if (schemePos != -1) {
            var schemeStart = schemePos
            for (i in schemePos - 1 downTo 0) {
                val c = remaining[i]
                if (c.isLetterOrDigit() || c == '+' || c == '-' || c == '.') {
                    schemeStart = i
                } else {
                    break
                }
            }
            if (schemeStart < schemePos) {
                val absStart = currentIdx + schemeStart
                if (bestMatch == null || absStart < bestMatch.first) {
                    var endOffset = schemePos + 3
                    val rest = remaining.substring(endOffset)
                    for (c in rest) {
                        if (c.isWhitespace() || c == ')' || c == ']') break
                        endOffset += 1
                    }
                    if (endOffset > schemePos + 3) {
                        bestMatch = Triple(absStart, currentIdx + endOffset, "http")
                        matchLen = 0
                        endLen = 0
                    }
                }
            }
        }

        val mailtoPos = remaining.indexOf("mailto:")
        if (mailtoPos != -1) {
            val absStart = currentIdx + mailtoPos
            if (bestMatch == null || absStart < bestMatch.first) {
                var endOffset = 7
                val rest = remaining.substring(7)
                for (c in rest) {
                    if (c.isWhitespace() || c == ')' || c == ']') break
                    endOffset += 1
                }
                if (endOffset > 7) {
                    bestMatch = Triple(absStart, currentIdx + endOffset, "http")
                    matchLen = 0
                    endLen = 0
                }
            }
        }

        if (bestMatch != null) {
            val (absStart, absEnd, marker) = bestMatch

            if (absStart > currentIdx) {
                val chunk = textStr.substring(currentIdx, absStart)
                builder.pushStyle(SpanStyle(color = baseColor, textDecoration = baseDecoration))
                appendHighlighted(builder, chunk, highlightRegex, highlightColor)
                builder.pop()
            }

            val chunk = textStr.substring(absStart, absEnd)
            val innerChunk = if (matchLen > 0) textStr.substring(absStart + matchLen, absEnd - endLen) else chunk

            when (marker) {
                "<!-- uid:" -> {}
                "**", "__" -> {
                    builder.pushStyle(SpanStyle(color = baseColor, fontWeight = FontWeight.Bold, textDecoration = baseDecoration))
                    appendHighlighted(builder, innerChunk, highlightRegex, highlightColor)
                    builder.pop()
                }
                "*", "_" -> {
                    builder.pushStyle(SpanStyle(color = baseColor, fontStyle = FontStyle.Italic, textDecoration = baseDecoration))
                    appendHighlighted(builder, innerChunk, highlightRegex, highlightColor)
                    builder.pop()
                }
                "~~" -> {
                    builder.pushStyle(SpanStyle(color = baseColor, textDecoration = TextDecoration.LineThrough))
                    appendHighlighted(builder, innerChunk, highlightRegex, highlightColor)
                    builder.pop()
                }
                "`" -> {
                    builder.pushStyle(SpanStyle(color = Color(0xFFCC9966), fontFamily = FontFamily.Monospace, textDecoration = baseDecoration))
                    appendHighlighted(builder, innerChunk, highlightRegex, highlightColor)
                    builder.pop()
                }
                "[]()" -> {
                    val mid = chunk.indexOf("](")
                    val display = chunk.substring(1, mid)
                    val url = chunk.substring(mid + 2, chunk.length - 1)
                    builder.withLink(LinkAnnotation.Url(url)) {
                        pushStyle(SpanStyle(color = Color(0xFF33B5E5), textDecoration = baseDecoration))
                        appendHighlighted(this, display, highlightRegex, highlightColor)
                        pop()
                    }
                }
                "[[" -> {
                    val split = innerChunk.indexOf('|')
                    val display = if (split != -1) innerChunk.substring(split + 1) else innerChunk
                    val target = if (split != -1) innerChunk.substring(0, split) else innerChunk
                    builder.withLink(LinkAnnotation.Clickable(tag = "wiki", linkInteractionListener = { onWikiLink?.invoke(target) })) {
                        pushStyle(SpanStyle(color = Color(0xFF33B5E5), textDecoration = baseDecoration))
                        appendHighlighted(this, display, highlightRegex, highlightColor)
                        pop()
                    }
                }
                "http" -> {
                    builder.withLink(LinkAnnotation.Url(chunk)) {
                        pushStyle(SpanStyle(color = Color(0xFF33B5E5), textDecoration = baseDecoration))
                        appendHighlighted(this, chunk, highlightRegex, highlightColor)
                        pop()
                    }
                }
            }
            currentIdx = absEnd
        } else {
            break
        }
    }

    if (currentIdx < textStr.length) {
        builder.pushStyle(SpanStyle(color = baseColor, textDecoration = baseDecoration))
        appendHighlighted(builder, textStr.substring(currentIdx), highlightRegex, highlightColor)
        builder.pop()
    }

    return builder.toAnnotatedString()
}

private val pluralOnePattern = Regex("""one=(.*?)(?:, \w+=|\})""")
private val pluralOtherPattern = Regex("""other=(.*?)(?:, \w+=|\})""")
private val pluralZeroPattern = Regex("""zero=(.*?)(?:, \w+=|\})""")

/**
 * Parses raw stringified Maps generated by the build script (e.g., "{one=1 item, other=X items}")
 * and extracts the correct pluralization string.
 */
fun resolvePluralMap(rawString: String, count: Int): String {
    if (rawString.trim().startsWith("{") && rawString.trim().endsWith("}")) {
        val oneMatch = pluralOnePattern.find(rawString)
        val otherMatch = pluralOtherPattern.find(rawString)
        val zeroMatch = pluralZeroPattern.find(rawString)

        return when (count) {
            0 -> zeroMatch?.groupValues?.get(1) ?: otherMatch?.groupValues?.get(1) ?: rawString
            1 -> oneMatch?.groupValues?.get(1) ?: otherMatch?.groupValues?.get(1) ?: rawString
            else -> otherMatch?.groupValues?.get(1) ?: rawString
        }
    }
    return rawString
}

tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}

// The pre-API-30 branch uses the deprecated LocationListener APIs because the
// LocationCallback overloads require API 30 while minSdk is 28.
@Suppress("DEPRECATION", "OVERRIDE_DEPRECATION")
suspend fun fetchCurrentLocation(context: Context): Location? {
    val locationManager = context.getSystemService(Context.LOCATION_SERVICE) as LocationManager
    var bestLocation: Location? = null
    try {
        for (provider in locationManager.getProviders(true)) {
            val l = locationManager.getLastKnownLocation(provider) ?: continue
            if (bestLocation == null || l.accuracy < bestLocation.accuracy) {
                bestLocation = l
            }
        }
    } catch (e: SecurityException) {
        // Ignore permission exceptions from disabled providers
    }

    // Return the cached location if it is less than 10 minutes old
    if (bestLocation != null && (System.currentTimeMillis() - bestLocation.time) < 10 * 60 * 1000) {
        return bestLocation
    }

    // Otherwise, attempt to fetch a fresh coordinate with a timeout
    return withTimeoutOrNull(5000) {
        suspendCancellableCoroutine<Location?> { cont ->
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    locationManager.getCurrentLocation(
                        LocationManager.NETWORK_PROVIDER,
                        null,
                        context.mainExecutor
                    ) { loc ->
                        if (cont.isActive) cont.resume(loc)
                    }
                } else {
                    val listener = object : LocationListener {
                        override fun onLocationChanged(loc: Location) {
                            if (cont.isActive) {
                                locationManager.removeUpdates(this)
                                cont.resume(loc)
                            }
                        }

                        override fun onStatusChanged(provider: String?, status: Int, extras: Bundle?) {}
                        override fun onProviderEnabled(provider: String) {}
                        override fun onProviderDisabled(provider: String) {}
                    }
                    locationManager.requestSingleUpdate(
                        LocationManager.NETWORK_PROVIDER,
                        listener,
                        Looper.getMainLooper()
                    )
                    cont.invokeOnCancellation { locationManager.removeUpdates(listener) }
                }
            } catch (e: Exception) {
                if (cont.isActive) cont.resume(bestLocation)
            }
        }
    } ?: bestLocation
}

object NfIcons {
    fun get(code: Int): String = String(Character.toChars(code))

    val CALENDARS_VIEW = get(0xf00f2)
    val TAGS_VIEW = get(0xf04fb)
    val LOCATION = get(0xef4b)
    val MAP_PIN = get(0xf276)
    val MAP = get(0xf279) // nf-fa-map (Filled)
    val MAP_MARKER_MULTIPLE = get(0xf1277) // nf-md-map_marker_multiple_outline
    val URL = get(0xf0c1)
    val GEO = get(0xf041)
    val CALENDAR = get(0xf073)
    val CALENDAR_CHECK = get(0xf274)
    val CALENDAR_XMARK = get(0xf273)
    val TAG = get(0xf02b)
    val TAG_OUTLINE = get(0xf04fc)
    val TAG_CHECK = get(0xf1a7a)
    val CHECK_CIRCLE = get(0xf058)
    val SETTINGS = get(0xe690)
    val REFRESH = get(0xf0450)
    val SYNC_ALERT = get(0xf04e7)
    val SYNC_OFF = get(0xf04e8)
    val DELETE = get(0xf1f8)
    val RESTORE = get(0xef90) // nf-fa-trash_can_arrow_up
    val CHECK = get(0xf00c)
    val CHECK_SQUARE = get(0xf14a)
    val CROSS = get(0xf00d)
    val UNDO = get(0xf0e2) // nf-fa-undo
    val REDO = get(0xf01e) // nf-fa-repeat
    val CHILD_ARROW = get(0xf149)
    val DETAILED_TRIANGLE = get(0xf01c6)

    val FAMILY_TREE = get(0xf160e)
    val EDIT_TREE = get(0xf1144)
    val TREE_FA = get(0xf1bb)
    val TREE_FAE = get(0xe21c)
    val TREE_MD = get(0xf0531)
    val PALM_TREE = get(0xf1055)
    val PINE_TREE = get(0xf0405)
    val PLUS_LOCK = get(0xf1a5d)

    val GOAL_ICONS = listOf(
        get(0xebf8), get(0xf04fe), get(0xf0a77), get(0xf4de),
        get(0xf11e), get(0xf023c), get(0xf140), get(0xf05dd),
        get(0xf08c9), get(0xf295), get(0xf1a04), get(0xf029a),
        get(0xf0873), get(0xf0874), get(0xf0875), get(0xf0995)
    )
    val LINK_LOCK = get(0xf10ba)
    val PLAY = get(0xeb2c)
    val PAUSE = get(0xf04c)
    val REPEAT = get(0xf0b6) // nf-fa-repeat_alt
    val REPEAT_VARIANT = get(0xf0547) // nf-md-repeat_variant
    val VISIBLE = get(0xea70)
    val HIDDEN = get(0xeae7)
    val WRITE_TARGET = get(0xf0cfb)
    val ADD = get(0xf067)
    val BACK = get(0xf060)
    val PRIORITY_UP = get(0xf0603)
    val PRIORITY_DOWN = get(0xf0604)
    val EDIT = get(0xf040)
    val ARROW_UP = get(0xf062)
    val ARROW_DOWN = get(0xf063)
    val ARROW_EXPAND_DOWN = get(0xf0796)
    val ARROW_EXPAND_UP = get(0xf0799)
    val HAND_STOP = get(0xf256)
    val FOCUS_FIELD = get(0xf0f4f)
    val LIST_CHECK = get(0xf0ae)
    val THUMB_TACK = get(0xf08d)
    val ARROW_LEFT = get(0xf060)
    val ARROW_RIGHT = get(0xf061)
    val TIMER_SETTINGS = get(0xf252)
    val GONDOLA = get(0xf0686)
    val ROCKET_OUTLINE = get(0xf13af)
    val ELEVATOR_UP = get(0xf12c1)
    val ESCALATOR_UP = get(0xf12bf)
    val SAVE_AS = get(0xeb4a)
    val ARROW_CIRCLE_UP = get(0xf0aa)
    val TRANSFER_UP = get(0xf0da3)
    val FLY = get(0xed43)
    val BALLOON = get(0xf0a26)
    val LINK = get(0xf0c1)
    val UNLINK = get(0xf127)
    val INFO = get(0xf129)
    val UNSYNCED = get(0xf0c2)
    val EXPORT = get(0xf093)
    val IMPORT = get(0xf019)
    val CLOUD_OFFLINE = get(0xf4ad)
    val HELP = get(0xf0625)
    val BLOCKED = get(0xf479)
    val CHILD = get(0xf0a89)
    val CLONE = get(0xf24d)
    val HEART_HAND = get(0xed9b)
    val CREDIT_CARD = get(0xf09d)
    val BANK = get(0xf0a27)
    val BITCOIN = get(0xf10f)
    val LITECOIN = get(0xf0a61)
    val ETHEREUM = get(0xed58)
    val SEARCH = get(0xf002)
    val SEARCH_STOP = get(0xeb4e)
    val MENU = get(0xf0c9)
    val DOTS_CIRCLE = get(0xf1978)
    val COPY = get(0xf0c5)
    val EXTERNAL_LINK = get(0xf08e)
    val DEBUG_STOP = get(0xead7)
    val MOVE = get(0xef0c)
    val MAP_LOCATION_DOT = get(0xee69)
    val WEB_CHECK = get(0xf0789)
    val EARTH_ASIA = get(0xee47)
    val EARTH_AMERICAS = get(0xee46)
    val EARTH_AFRICA = get(0xee45)
    val EARTH_GENERIC = get(0xf01e7)
    val PLANET = get(0xe22e)
    val GALAXY = get(0xe243)
    val ISLAND = get(0xf104f)
    val COMPASS = get(0xebd5)
    val MOUNTAINS = get(0xe2a6)
    val GLOBE = get(0xf0ac)
    val GLOBEMODEL = get(0xf08e9)
    val BELL = get(0xf0f3)
    val HOURGLASS_START = get(0xf251)
    val HOURGLASS_END = get(0xf253)
    val TIMER_PLUS = get(0xf1ae3)

    // RANDOM_ICONS
    val DICE_D20 = get(0xeef5)
    val DICE_D6 = get(0xeef6)
    val DICE_MULTIPLE = get(0xf1156)
    val AUTO_FIX = get(0xf0068)
    val CRYSTAL_BALL = get(0xf0b2f)
    val ATOM = get(0xe27f)
    val CAT = get(0xeeed)
    val CAT_MD = get(0xf011b)
    val UNICORN = get(0xf15c2)
    val UNICORN_VARIANT = get(0xf15c3)
    val RAINBOW = get(0xef26)
    val FRUIT_CHERRIES = get(0xf1042)
    val FRUIT_PINEAPPLE = get(0xf1046)
    val FRUIT_PEAR = get(0xf1a0e)
    val DOG = get(0xf0a43)
    val PHOENIX = get(0xe860)
    val LINUX = get(0xf17c)
    val TORTOISE = get(0xf0d3b)
    val FACE_SMILE_WINK = get(0xeda9)
    val ROBOT_LOVE_OUTLINE = get(0xf16a6)
    val BOW_ARROW = get(0xf1841)
    val BULLSEYE_ARROW = get(0xf08c9)
    val COINS = get(0xe26b)
    val COW = get(0xeef1)
    val DOLPHIN = get(0xf18b4)
    val KIWI_BIRD = get(0xedff)
    val DUCK = get(0xf01e5)
    val FAE_TREE = get(0xe21c)
    val FA_TREE = get(0xf1bb)
    val MD_TREE = get(0xf0531)
    val PLANT = get(0xe22f)
    val JOURNAL = get(0xf02d)
    val NEW_FILE = get(0xea7f)
    val WIZARD_HAT = get(0xf1477)
    val STAR_SHOOTING_OUTLINE = get(0xf1742)
    val WEATHER_STARS = get(0xe370)
    val KOALA = get(0xf173f)
    val SPIDER_THREAD = get(0xf11eb)
    val SQUIRREL = get(0xf483)
    val MUSHROOM_OUTLINE = get(0xf07e0)
    val FLOWER = get(0xf024a)
    val BEE_FLOWER = get(0xf0fa2)
    val LINUX_FREEBSD = get(0xf30c)
    val ARCHIVE_ARROW_UP = get(0xf125b)
    val BUG = get(0xf188)
    val WEATHER_SUNNY = get(0xf0599)
    val FROG = get(0xedf8)
    val BINOCULARS = get(0xf00a5)
    val ORANGE = get(0xe2a7)
    val SNOWMAN = get(0xef6a)
    val GNU = get(0xe779)
    val RUST = get(0xe7a8)
    val R_BOX = get(0xf0c1e)
    val PEPPER_HOT = get(0xef8b)
    val SIGN_POST = get(0xf277)
    val DATABASE = get(0xf01bc)
    val DATABASE_EYE_OUTLINE = get(0xf1922)

    val RELATED_FEMALE_FEMALE = get(0xf0a5a)
    val RELATED_MALE_MALE = get(0xf0a5e)
    val RELATED_MALE_FEMALE = get(0xf02e8)
}

fun getRandomRelatedIcon(
    uid1: String,
    uid2: String,
): String {
    val (first, second) =
        if (uid1 < uid2) {
            Pair(uid1, uid2)
        } else {
            Pair(uid2, uid1)
        }
    val hash = (first + second).fold(0) { acc, c -> (acc * 31 + c.code) and 0x7FFFFFFF }
    return when (hash % 3) {
        0 -> NfIcons.RELATED_FEMALE_FEMALE
        1 -> NfIcons.RELATED_MALE_MALE
        else -> NfIcons.RELATED_MALE_FEMALE
    }
}

fun getRandomScrollToTopIcon(): String {
    val icons =
        listOf(
            NfIcons.GONDOLA,
            NfIcons.ROCKET_OUTLINE,
            NfIcons.ELEVATOR_UP,
            NfIcons.ESCALATOR_UP,
            NfIcons.ARROW_CIRCLE_UP,
            NfIcons.TRANSFER_UP,
            NfIcons.FLY,
            NfIcons.BALLOON,
        )
    return icons.random()
}

@Composable
fun <T> DropdownPicker(
    label: String,
    selected: T,
    options: List<Pair<T, String>>,
    onSelect: (T) -> Unit,
    modifier: Modifier = Modifier
) {
    val expanded = remember { mutableStateOf(false) }
    Box(modifier = modifier) {
        OutlinedCard(
            modifier = Modifier.fillMaxWidth().clickable { expanded.value = true }
        ) {
            Row(
                modifier = Modifier.padding(12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                Text(options.find { it.first == selected }?.second ?: label, maxLines = 1, overflow = TextOverflow.Ellipsis)
                NfIcon(NfIcons.ARROW_DOWN, 12.sp)
            }
        }
        DropdownMenu(
            expanded = expanded.value,
            onDismissRequest = { expanded.value = false }
        ) {
            options.forEach { (value, name) ->
                DropdownMenuItem(
                    text = { Text(name) },
                    onClick = { onSelect(value); expanded.value = false }
                )
            }
        }
    }
}

@Composable
fun NfIcon(
    text: String,
    size: TextUnit = 24.sp,
    color: Color = MaterialTheme.colorScheme.onSurface,
    lineHeight: TextUnit = TextUnit.Unspecified,
    contentDescription: String? = null,
) {
    val semantics = if (contentDescription != null) {
        Modifier.clearAndSetSemantics { this.contentDescription = contentDescription }
    } else {
        // Decorative icon (always paired with a text label): hide the raw
        // glyph from screen readers, like material3's Icon does.
        Modifier.clearAndSetSemantics { }
    }
    Text(
        text = text,
        fontFamily = NerdFont,
        fontSize = size,
        color = color,
        lineHeight = lineHeight,
        modifier = semantics,
    )
}

fun parseHexColor(hex: String): Color =
    try {
        var clean = hex.removePrefix("#")
        if (clean.length > 6) {
            clean = clean.take(6)
        }
        val colorInt = android.graphics.Color.parseColor("#$clean")
        Color(colorInt)
    } catch (e: Exception) {
        Color.Gray
    }

@Composable
fun HeatmapRow(history: List<Float>) {
    Row(horizontalArrangement = Arrangement.spacedBy(2.dp), verticalAlignment = Alignment.CenterVertically) {
        for (pct in history) {
            val color = when {
                pct >= 1.0f -> Color(0xFF4CAF50) // Green
                pct > 0f -> Color(0xFFFFB300) // Yellow
                else -> Color.DarkGray
            }
            Box(
                modifier = Modifier
                    .size(6.dp)
                    .background(color, RoundedCornerShape(1.dp))
            )
        }
    }
}

fun getTagColor(tag: String, isDark: Boolean): Color {
    val h = ((tag.hashCode() and Int.MAX_VALUE) % 360).toFloat()

    // Dynamic Saturation and Value based on theme
    val s = if (isDark) 0.6f else 0.9f // Lower saturation in dark mode for better legibility
    val v = if (isDark) 0.9f else 0.4f // High brightness for dark mode, Low brightness for light mode

    return Color.hsv(h, s, v)
}


fun getTaskTextColor(
    prio: Int,
    isDone: Boolean,
    isDark: Boolean,
): Color {
    if (isDone) return Color.Gray
    return when (prio) {
        1 -> Color(0xFFFF4444)

        2 -> Color(0xFFFF6633)

        3 -> Color(0xFFFF8800)

        4 -> Color(0xFFFFBB33)

        5 -> Color(0xFFFFD700)

        6 -> Color(0xFFD9D98C)

        7 -> Color(0xFFB3BFC6)

        8 -> Color(0xFFA699CC)

        9 -> Color(0xFF998CA6)

        // Use Unspecified so Text() components use the active theme's onSurface color automatically
        else -> Color.Unspecified
    }
}

fun formatDuration(
    minMinutes: UInt,
    maxMinutes: UInt? = null,
    isEstimate: Boolean = false
): String {
    val min = minMinutes.toInt()

    fun fmt(m: Int): String =
        when {
            m >= 525600 -> "${m / 525600}y"
            m >= 43200 -> "${m / 43200}mo"
            m >= 10080 -> "${m / 10080}w"
            m >= 1440 -> "${m / 1440}d"
            m >= 60 -> "${m / 60}h"
            else -> "${m}m"
        }

    val minStr = fmt(min)

    // Only include the estimate prefix when appropriate
    val prefix = if (isEstimate) "~" else ""

    return if (maxMinutes != null && maxMinutes > minMinutes) {
        val maxStr = fmt(maxMinutes.toInt())
        "$prefix$minStr-$maxStr"
    } else {
        "$prefix$minStr"
    }
}

fun formatDurationHuman(mins: Long): String {
    if (mins == 0L) return "0m"
    val parts = mutableListOf<String>()
    var rem = mins
    val y = rem / 525600; if (y > 0) { parts.add("${y}y"); rem %= 525600 }
    val mo = rem / 43200; if (mo > 0) { parts.add("${mo}mo"); rem %= 43200 }
    val w = rem / 10080; if (w > 0) { parts.add("${w}w"); rem %= 10080 }
    val d = rem / 1440; if (d > 0) { parts.add("${d}d"); rem %= 1440 }
    val h = rem / 60; if (h > 0) { parts.add("${h}h"); rem %= 60 }
    if (rem > 0 || parts.isEmpty()) { parts.add("${rem}m") }
    return parts.joinToString(" ")
}

fun randomSessionExample(): String {
    val examples = listOf("30m", "1h", "2h", "6h", "14:00-15:30", "09:00-10:15")
    return examples.random()
}

fun formatPairedDuration(spentMins: Int, targetMins: Int): Pair<String, String> {
    val (cStr, tStr) = if (targetMins > 0 && targetMins % 1440 == 0) {
        val t = targetMins / 1440
        val c = spentMins.toFloat() / 1440f
        val formattedC = "%.1fd".format(Locale.US, c).replace(".0d", "d")
        Pair(formattedC, "${t}d")
    } else if (targetMins > 0 && targetMins % 60 == 0) {
        val t = targetMins / 60
        val c = spentMins.toFloat() / 60f
        val formattedC = "%.1fh".format(Locale.US, c).replace(".0h", "h")
        Pair(formattedC, "${t}h")
    } else {
        Pair("${spentMins}m", "${targetMins}m")
    }

    val cSuffix = cStr.filter { it.isLetter() }
    val tSuffix = tStr.filter { it.isLetter() }

    return if (cSuffix == tSuffix && cSuffix.isNotEmpty()) {
        val stripped = cStr.removeSuffix(cSuffix)
        Pair(stripped, tStr)
    } else {
        if (spentMins == 0) Pair("0", tStr) else Pair(cStr, tStr)
    }
}

private val timeFormatter = DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm")



fun formatIsoToLocal(isoString: String): String {
    return try {
        val instant = OffsetDateTime.parse(isoString).toInstant()
        val zone = ZoneId.systemDefault()
        instant.atZone(zone).format(timeFormatter)
    } catch (e: Exception) {
        // Fallback for malformed strings or unexpected formats
        isoString.take(16).replace("T", " ")
    }
}

fun getSyntaxColor(kind: MobileSyntaxType, text: String, isDark: Boolean): Color? {
    return when (kind) {
        MobileSyntaxType.PRIORITY -> {
            val p = text.trimStart('!').toIntOrNull() ?: 0
            getTaskTextColor(p, false, isDark)
        }
        MobileSyntaxType.DUE_DATE -> Color(0xFF42A5F5)
        MobileSyntaxType.START_DATE -> Color(0xFF66BB6A)
        MobileSyntaxType.RECURRENCE -> Color(0xFFAB47BC)
        MobileSyntaxType.DURATION -> Color(0xFF9E9E9E)
        MobileSyntaxType.TAG -> {
            val tagName = text.trimStart('#').replace("\"", "")
            getTagColor(tagName, isDark)
        }
        MobileSyntaxType.LOCATION -> Color(0xFFFFB300)
        MobileSyntaxType.URL -> Color(0xFF4FC3F7)
        MobileSyntaxType.GEO -> Color(0xFF757575)
        MobileSyntaxType.DESCRIPTION -> Color(0xFF757575)
        MobileSyntaxType.REMINDER -> Color(0xFFFF7043)
        MobileSyntaxType.CALENDAR -> Color(0xFFE91E63)
        MobileSyntaxType.FILTER -> Color(0xFF00BCD4)
        MobileSyntaxType.OPERATOR -> Color(0xFFFF4081)
        MobileSyntaxType.GOAL -> Color(0xFF00BFA5)
        MobileSyntaxType.COLLECTION -> Color(0xFFE57373)
        MobileSyntaxType.WIKI_LINK -> Color(0xFF4FC3F7)
        MobileSyntaxType.DEPENDENCY -> Color(0xFFFF9800)
        MobileSyntaxType.RELATION -> Color(0xFF64B5F6)
        MobileSyntaxType.PARENT -> Color(0xFF81C784)
        MobileSyntaxType.NOTE -> Color(0xFF9E9E9E)
        MobileSyntaxType.PIN -> Color(0xFFFF7043)
        else -> null
    }
}

// Precompiled markdown patterns; MarkdownTransformation rebuilds its style
// list on every keystroke, so the Regex objects themselves stay at file level.
private val mdUidCommentPattern = Regex("""<!-- uid:.*?-->""")
private val mdWikiLinkPattern = Regex("""\[\[.*?\]\]""")
private val mdMarkdownLinkPattern = Regex("""\[.*?\]\(.*?\)""")
private val mdUrlPattern = Regex("""[a-zA-Z][a-zA-Z0-9+.-]*://[^\s)]+""")
private val mdMailtoPattern = Regex("""mailto:[^\s)]+""")
private val mdBoldStarPattern = Regex("""\*\*.*?\*\*""")
private val mdBoldUnderlinePattern = Regex("""__.*?__""")
private val mdStrikethroughPattern = Regex("""~~.*?~~""")
private val mdItalicStarPattern = Regex("""(?<!\*)\*(?!\*).*?(?<!\*)\*(?!\*)""")
private val mdItalicUnderlinePattern = Regex("""(?<!_)_(?!_).*?(?<!_)_(?!_)""")
private val mdInlineCodePattern = Regex("""`.*?`""")
private val mdNumberedCheckboxPattern = Regex("""^\d+\.\s*\[""")
private val mdNumberedListItemPattern = Regex("""^\d+\.\s""")
private val mdHeaderPattern = Regex("""^#{1,6} """)

class MarkdownTransformation(val isDark: Boolean, val api: CfaitMobile? = null) : VisualTransformation {
    private val lineCache = LruCache<String, List<AnnotatedString.Range<SpanStyle>>>(1000)
    private var lastRaw: String? = null
    private var lastTransformed: TransformedText? = null

    override fun filter(text: AnnotatedString): TransformedText {
        val raw = text.text
        if (raw == lastRaw && lastTransformed != null) {
            return lastTransformed!!
        }
        val builder = AnnotatedString.Builder(raw)

        val headerColor = Color(0xFFFF9800) // Orange
        val linkColor = Color(0xFF33B5E5) // Cyan
        val dimColor = Color(0x80808080) // Gray
        val checkboxColor = Color(0xFF66BB6A) // Greenish
        val codeColor = Color(0xFFCC9966) // Brown/Orange
        val quoteColor = if (isDark) Color(0xFFAAAAAA) else Color(0xFF666666)
        val tableColor = Color(0xFF4DB6AC) // Teal

        val inlinePatterns = listOf(
            Pair(mdUidCommentPattern, SpanStyle(color = dimColor, fontStyle = FontStyle.Italic)),
            Pair(mdWikiLinkPattern, SpanStyle(color = linkColor, fontWeight = FontWeight.Bold)),
            Pair(mdMarkdownLinkPattern, SpanStyle(color = linkColor, fontWeight = FontWeight.Bold)),
            Pair(mdUrlPattern, SpanStyle(color = linkColor, fontWeight = FontWeight.Bold)),
            Pair(mdMailtoPattern, SpanStyle(color = linkColor, fontWeight = FontWeight.Bold)),
            Pair(mdBoldStarPattern, SpanStyle(fontWeight = FontWeight.Bold)),
            Pair(mdBoldUnderlinePattern, SpanStyle(fontWeight = FontWeight.Bold)),
            Pair(mdStrikethroughPattern, SpanStyle(textDecoration = TextDecoration.LineThrough)),
            Pair(mdItalicStarPattern, SpanStyle(fontStyle = FontStyle.Italic)),
            Pair(mdItalicUnderlinePattern, SpanStyle(fontStyle = FontStyle.Italic)),
            Pair(mdInlineCodePattern, SpanStyle(color = codeColor, fontFamily = FontFamily.Monospace))
        )

        var lineStart = 0
        val lines = raw.split('\n')

        for (line in lines) {
            val lineEnd = lineStart + line.length

            val cachedStyles = lineCache.get(line)
            if (cachedStyles != null) {
                for (style in cachedStyles) {
                    builder.addStyle(style.item, lineStart + style.start, lineStart + style.end)
                }
                lineStart = lineEnd + 1
                continue
            }

            val newStyles = mutableListOf<AnnotatedString.Range<SpanStyle>>()
            val trimmed = line.trimStart()
            var afterMarker = 0

            if (trimmed.startsWith("```")) {
                newStyles.add(AnnotatedString.Range(SpanStyle(color = codeColor, fontFamily = FontFamily.Monospace), 0, line.length))
                afterMarker = line.length
            } else if (mdHeaderPattern.containsMatchIn(trimmed)) {
                newStyles.add(AnnotatedString.Range(SpanStyle(color = headerColor, fontWeight = FontWeight.Bold), 0, line.length))
                afterMarker = line.length
            } else if (trimmed.startsWith("> ")) {
                newStyles.add(AnnotatedString.Range(SpanStyle(color = quoteColor, fontStyle = FontStyle.Italic), 0, line.length))
                afterMarker = line.length
            } else if (trimmed.startsWith("|") && trimmed.substring(1).contains("|")) {
                newStyles.add(AnnotatedString.Range(SpanStyle(color = tableColor, fontFamily = FontFamily.Monospace), 0, line.length))
                afterMarker = line.length
            } else if (trimmed.startsWith("- [") || trimmed.startsWith("* [") || trimmed.startsWith("+ [") || mdNumberedCheckboxPattern.containsMatchIn(trimmed)) {
                val cbStart = line.indexOf('[')
                if (cbStart != -1 && cbStart + 2 < line.length && line[cbStart + 2] == ']') {
                    newStyles.add(AnnotatedString.Range(SpanStyle(color = checkboxColor), cbStart, cbStart + 3))
                    afterMarker = cbStart + 4
                }
            } else {
                val indent = line.length - trimmed.length
                if (trimmed.startsWith("- ") || trimmed.startsWith("* ") || trimmed.startsWith("+ ")) {
                    afterMarker = indent + 2
                } else {
                    val match = mdNumberedListItemPattern.find(trimmed)
                    if (match != null) {
                        afterMarker = indent + match.value.length
                    } else {
                        afterMarker = indent
                    }
                }
            }

            if (api != null && afterMarker > 0 && afterMarker < line.length) {
                val rest = line.substring(afterMarker)
                val hasSmartSyntax = rest.indexOfAny(charArrayOf('!', '@', '^', '~', '#', '[')) != -1 ||
                                     rest.contains("rem:", true) ||
                                     rest.contains("spent:", true) ||
                                     rest.contains("done:", true) ||
                                     rest.contains("loc:", true) ||
                                     rest.contains("url:", true) ||
                                     rest.contains("geo:", true) ||
                                     rest.contains("col:", true) ||
                                     rest.contains("dep:", true) ||
                                     rest.contains("rel:", true)
                if (hasSmartSyntax) {
                    try {
                        val tokens = api.parseSmartString(rest, false)
                        for (token in tokens) {
                            if (token.kind == MobileSyntaxType.TEXT) continue
                            val spanColor = getSyntaxColor(token.kind, rest.substring(token.start, token.end), isDark)
                            if (spanColor != null) {
                                val weight = if (token.kind == MobileSyntaxType.PRIORITY || token.kind == MobileSyntaxType.TAG || token.kind == MobileSyntaxType.CALENDAR || token.kind == MobileSyntaxType.OPERATOR) FontWeight.Bold else FontWeight.Normal
                                newStyles.add(AnnotatedString.Range(SpanStyle(color = spanColor, fontWeight = weight), afterMarker + token.start, afterMarker + token.end))
                            }
                        }
                    } catch (e: Exception) {}
                }
            }

            try {
                for ((regex, style) in inlinePatterns) {
                    regex.findAll(line).forEach { match ->
                        newStyles.add(AnnotatedString.Range(style, match.range.first, match.range.last + 1))
                    }
                }
            } catch (e: Exception) {
                // Ignore regex bounds errors
            }

            lineCache.put(line, newStyles)

            for (style in newStyles) {
                builder.addStyle(style.item, lineStart + style.start, lineStart + style.end)
            }

            lineStart = lineEnd + 1
        }

        val result = TransformedText(builder.toAnnotatedString(), OffsetMapping.Identity)
        lastRaw = raw
        lastTransformed = result
        return result
    }
}

class SmartSyntaxTransformation(
    val api: CfaitMobile,
    val isDark: Boolean,
    val isSearch: Boolean = false
) : VisualTransformation {
    private var lastRaw: String? = null
    private var lastTransformed: TransformedText? = null

    override fun filter(text: AnnotatedString): TransformedText {
        val raw = text.text
        if (raw == lastRaw && lastTransformed != null) {
            return lastTransformed!!
        }
        val builder = AnnotatedString.Builder(raw)

        try {
            val tokens = api.parseSmartString(raw, isSearch)

            for (token in tokens) {
                if (token.start >= raw.length || token.end > raw.length) continue
                if (token.kind == MobileSyntaxType.TEXT) continue

                val sub = raw.substring(token.start, token.end)
                val spanColor = getSyntaxColor(token.kind, sub, isDark)

                if (spanColor != null) {
                    val weight =
                        if (token.kind == MobileSyntaxType.PRIORITY
                            || token.kind == MobileSyntaxType.TAG
                            || token.kind == MobileSyntaxType.CALENDAR
                            || token.kind == MobileSyntaxType.OPERATOR
                        ) {
                            FontWeight.Bold
                        } else {
                            FontWeight.Normal
                        }

                    builder.addStyle(
                        SpanStyle(color = spanColor, fontWeight = weight),
                        token.start,
                        token.end,
                    )
                }
            }
        } catch (e: Exception) {
        }

        val result = TransformedText(builder.toAnnotatedString(), OffsetMapping.Identity)
        lastRaw = raw
        lastTransformed = result
        return result
    }
}

/**
 * Adapts a legacy [VisualTransformation] to the state-based [OutputTransformation] API used by
 * [TextFieldState]. The app's highlighters are styling-only and report [OffsetMapping.Identity],
 * so re-applying their span styles to the output buffer reproduces the previous rendering. The
 * buffer already holds the raw state text; only a content difference (none of the app's
 * transformations produce one) would require a replace.
 */
fun VisualTransformation.asOutputTransformation(): OutputTransformation = OutputTransformation {
    val raw = asCharSequence().toString()
    val transformed = filter(AnnotatedString(raw))
    if (transformed.text.text != raw) {
        replace(0, length, transformed.text.text)
    }
    for (range in transformed.text.spanStyles) {
        addStyle(range.item, range.start, range.end)
    }
}

/**
 * A plain copy of a text field's text and cursor/selection, used by the app's custom undo/redo
 * stacks (the framework's built-in [androidx.compose.foundation.text.input.TextFieldState] undo
 * history is intentionally not used).
 */
data class FieldSnapshot(val text: String, val selection: TextRange)

fun TextFieldState.snapshot(): FieldSnapshot = FieldSnapshot(text.toString(), selection)

/**
 * Restores [s] into this state. This is a programmatic edit: it does not run the field's
 * [InputTransformation]s, so restoring from the undo/redo stacks does not re-record history.
 */
fun TextFieldState.restore(s: FieldSnapshot) {
    edit {
        replace(0, length, s.text)
        selection = s.selection
    }
}

/**
 * An [InputTransformation] that invokes [onUserEdit] with the field's new [FieldSnapshot] whenever
 * a user edit changes the text. It observes the buffer after any earlier transformations in the
 * chain have run, so it sees the final (filtered) text, and it never modifies the buffer itself.
 *
 * Because it is an input transformation it only fires for user edits (IME, gestures, hardware
 * keyboard, paste) — not for programmatic [TextFieldState.edit] calls such as banner taps,
 * auto-indent, undo/redo, or reloads — which keeps the custom undo/redo stacks clean.
 */
fun TextFieldState.undoPushTransform(onUserEdit: (FieldSnapshot) -> Unit): InputTransformation =
    InputTransformation {
        val newText = asCharSequence().toString()
        if (newText != originalText.toString()) {
            onUserEdit(FieldSnapshot(newText, selection))
        }
    }

/**
 * An [InputTransformation] implementing list auto-indentation on Enter: if the user pressed Enter
 * at the end of a list item, insert the matching prefix (e.g. "- [ ] " with preserved indentation)
 * on the new line, or remove an empty item to exit the list. Runs as part of the user edit, so the
 * indented result is recorded as a single step in the custom undo/redo stacks.
 */
fun InputTransformation.listAutoIndent(api: CfaitMobile): InputTransformation =
    this.then(
        InputTransformation {
            val newText = asCharSequence().toString()
            val oldText = originalText.toString()
            val oldSel = originalSelection
            // Only react to a single '\n' inserted exactly at the previous cursor position.
            if (newText.length != oldText.length + 1) return@InputTransformation
            if (selection.start != oldSel.start + 1) return@InputTransformation
            if (newText.getOrNull(oldSel.start) != '\n') return@InputTransformation

            val cursor = oldSel.start
            val lineStart = oldText.lastIndexOf('\n', cursor - 1).let { if (it == -1) 0 else it + 1 }
            val prevLine = oldText.substring(lineStart, cursor)
            val prefix = api.extractListPrefix(prevLine)
            if (prefix.isEmpty()) return@InputTransformation

            if (prevLine.trim() == prefix.trim()) {
                // Empty item: remove the newline and the empty item (exit the list).
                replace(lineStart, cursor + 1, "")
                selection = TextRange(lineStart)
            } else {
                // Auto-indent the next item.
                replace(cursor + 1, cursor + 1, prefix)
                selection = TextRange(cursor + 1 + prefix.length)
            }
        }
    )

/** The line containing [cursor]: its start offset in [text], its content, and the cursor offset within the line. */
private data class LineAt(val lineStart: Int, val line: String, val localCursor: Int)

private fun lineAt(text: CharSequence, cursor: Int): LineAt {
    val start = text.lastIndexOf('\n', cursor - 1).let { if (it == -1) 0 else it + 1 }
    val end = text.indexOf('\n', cursor).let { if (it == -1) text.length else it }
    return LineAt(start, text.substring(start, end), cursor - start)
}

@Composable
fun CursorContextBanner(
    api: CfaitMobile,
    state: TextFieldState,
    contextUid: String? = null,
    onNavigate: ((String) -> Unit)? = null
) {
    val cursor = state.selection.start
    val text = state.text.toString()

    var suggestions by remember { mutableStateOf<List<MobileSuggestion>>(emptyList()) }
    var suggestionsText by remember { mutableStateOf("") }
    var activeToken by remember { mutableStateOf<MobileSyntaxToken?>(null) }
    var resolvedDep by remember { mutableStateOf<MobileResolvedDependency?>(null) }
    var rawWord by remember { mutableStateOf("") }

    LaunchedEffect(text, cursor) {
        // Debounce: cursor drags and fast typing restart this effect repeatedly; only run the
        // (FFI) lookup once the cursor has been still for a moment.
        delay(300)
        val (lineStart, currentLine, localCursor) = lineAt(text, cursor)

        suggestions = withContext(Dispatchers.IO) {
            api.suggest(currentLine, localCursor).map { s ->
                MobileSuggestion(
                    replacement = s.replacement,
                    display = s.display,
                    description = s.description,
                    rangeStart = s.rangeStart + lineStart,
                    rangeEnd = s.rangeEnd + lineStart
                )
            }
        }
        // Record the text these suggestions were computed from, so a tap on a stale
        // suggestion (the text changed in the meantime) is ignored instead of corrupting
        // the field with out-of-range replacements.
        suggestionsText = text
    }

    LaunchedEffect(cursor, text) {
        delay(300)
        try {
            val (_, currentLine, localCursor) = lineAt(text, cursor)

            val tokens = withContext(Dispatchers.IO) {
                api.parseSmartString(currentLine, false)
            }
            val token = tokens.find { localCursor >= it.start && localCursor <= it.end &&
                (it.kind == MobileSyntaxType.DEPENDENCY ||
                 it.kind == MobileSyntaxType.RELATION ||
                 it.kind == MobileSyntaxType.WIKI_LINK)
            }

            if (token != null) {
                val word = currentLine.substring(token.start, token.end)
                if (token != activeToken || word != rawWord) {
                    activeToken = token
                    rawWord = word
                    resolvedDep = withContext(Dispatchers.IO) {
                        api.getTokenContext(word, token.kind, contextUid)
                    }
                }
            } else {
                activeToken = null
                resolvedDep = null
            }
        } catch (e: Exception) {
            activeToken = null
            resolvedDep = null
        }
    }

    // A [[wiki link]] that resolves to an existing task opens it (mirroring the
    // desktop ctrl+o); partial links fall through to autocomplete instead.
    val isFoundWiki = activeToken != null && resolvedDep != null &&
        activeToken!!.kind == MobileSyntaxType.WIKI_LINK &&
        resolvedDep!!.isFound

    if (isFoundWiki || (suggestions.isEmpty() && activeToken != null && resolvedDep != null)) {
        val isDep = activeToken!!.kind == MobileSyntaxType.DEPENDENCY
        val isWiki = activeToken!!.kind == MobileSyntaxType.WIKI_LINK
        val iconChar = if (!resolvedDep!!.isFound && isWiki) NfIcons.NEW_FILE else if (!resolvedDep!!.isFound) NfIcons.SYNC_ALERT else if (isDep) NfIcons.BLOCKED else NfIcons.LINK
        val color = if (!resolvedDep!!.isFound && isWiki) Color(0xFF4FC3F7) else if (!resolvedDep!!.isFound) Color(0xFFE53935) else if (isDep) Color(0xFFFF9800) else Color(0xFF42A5F5)
        val scope = rememberCoroutineScope()

        Box(
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = 8.dp)
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(color.copy(alpha = 0.1f), RoundedCornerShape(6.dp))
                    .border(1.dp, color.copy(alpha = 0.5f), RoundedCornerShape(6.dp))
                    .then(if (onNavigate != null && (resolvedDep!!.isFound || isWiki)) Modifier.clickable {
                        if (resolvedDep!!.isFound) {
                            onNavigate(resolvedDep!!.uid)
                        } else {
                            scope.launch(Dispatchers.IO) {
                                try {
                                    val targetUid = api.openWikiLink(rawWord, contextUid, null)
                                    onNavigate(targetUid)
                                } catch (e: Exception) {
                                    // Ignore
                                }
                            }
                        }
                    } else Modifier)
                    .padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                NfIcon(iconChar, 14.sp, color)
                Spacer(Modifier.width(8.dp))
                Text(
                    text = if (resolvedDep!!.isFound) "$rawWord ➔ ${resolvedDep!!.summary}" else if (isWiki) "Create '$rawWord'" else "$rawWord (tap to create)",
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Bold,
                    color = color,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
        }
    } else if (suggestions.isNotEmpty()) {
        LazyRow(
            modifier = Modifier
                .fillMaxWidth()
                .background(Color.Black.copy(alpha = 0.2f), RoundedCornerShape(6.dp))
                .border(1.dp, Color.Gray.copy(alpha = 0.2f), RoundedCornerShape(6.dp))
                .padding(4.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            items(suggestions.size) { i ->
                val s = suggestions[i]
                val color = if (s.display.startsWith("#")) {
                    Color(0xFF64B5F6)
                } else if (s.display.startsWith("@@")) {
                    Color(0xFFFFB300)
                } else if (s.display.startsWith(":")) {
                    Color(0xFFAB47BC)
                } else {
                    Color(0xFF4FC3F7)
                }

                Button(
                    onClick = {
                        // Ignore taps on suggestions computed from an older version of the text.
                        if (state.text.toString() != suggestionsText) return@Button
                        val globalStart = s.rangeStart
                        val globalEnd = s.rangeEnd
                        val replacementText = s.replacement + if (globalEnd < text.length) "" else " "
                        state.edit {
                            replace(globalStart, globalEnd, replacementText)
                            selection = TextRange(globalStart + replacementText.length)
                        }
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = Color.Transparent),
                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp)
                ) {
                    Text(s.display, color = color, fontWeight = FontWeight.Bold, fontSize = 14.sp)
                    if (s.description.isNotEmpty()) {
                        Spacer(Modifier.width(4.dp))
                        Text(s.description, color = Color.Gray, fontSize = 12.sp)
                    }
                }
            }
        }
        Spacer(Modifier.height(8.dp))
    }
}

// A single shared scope so repeated triggers coalesce into sequential syncs instead of
// each spawning its own (potentially concurrent) one.
private val backgroundSyncScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
private val syncInFlight = AtomicBoolean(false)
private val syncPending = AtomicBoolean(false)

fun triggerBackgroundSync(context: Context, api: CfaitMobile) {
    syncPending.set(true)
    startBackgroundSyncIfIdle(context, api)
}

private fun startBackgroundSyncIfIdle(context: Context, api: CfaitMobile) {
    if (!syncInFlight.compareAndSet(false, true)) return
    backgroundSyncScope.launch {
        try {
            while (syncPending.getAndSet(false)) {
                runBackgroundSync(context, api)
            }
        } finally {
            syncInFlight.set(false)
            // A trigger that arrived between the loop exit and clearing the in-flight flag
            // must not be lost.
            if (syncPending.getAndSet(false)) startBackgroundSyncIfIdle(context, api)
        }
    }
}

private suspend fun runBackgroundSync(context: Context, api: CfaitMobile) {
    var errorMsg: String? = null
    try {
        api.syncJournal()
    } catch (e: Exception) {
        // Ignore network failures silently, the red sync icon will remain
        errorMsg = e.message
    } finally {
        val intent = Intent(NotificationActionWorker.BROADCAST_REFRESH)
        intent.putExtra(NotificationActionWorker.KEY_SYNC_ERROR, errorMsg)
        intent.setPackage(context.packageName)
        context.sendBroadcast(intent)
    }
}


