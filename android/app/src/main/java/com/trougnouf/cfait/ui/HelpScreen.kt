// SPDX-License-Identifier: GPL-3.0-or-later
package com.trougnouf.cfait.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.widget.Toast
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.trougnouf.cfait.R
import com.trougnouf.cfait.core.CfaitMobile
import com.trougnouf.cfait.core.HelpTab
import com.trougnouf.cfait.core.MobileHelpCategoryData
import com.trougnouf.cfait.core.MobileHelpItem
import com.trougnouf.cfait.util.showToast
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HelpScreen(api: CfaitMobile, onBack: () -> Unit) {
    val context = LocalContext.current
    val coroutineScope = rememberCoroutineScope()

    // Fetch categorized data structure from Rust backend, off the main thread
    val helpData = produceState<List<MobileHelpCategoryData>?>(null) {
        value = withContext(Dispatchers.IO) { api.getHelpData() }
    }
    val pagerState = rememberPagerState(pageCount = { helpData.value?.size ?: 0 })

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.help_about)) },
                navigationIcon = {
                    IconButton(onClick = onBack) { NfIcon(NfIcons.BACK, 20.sp, contentDescription = stringResource(R.string.back)) }
                },
            )
        },
    ) { padding ->
        Column(modifier = Modifier.padding(padding).fillMaxSize()) {
            val data = helpData.value
            if (data == null) {
                Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator()
                }
            } else {
                // Swipeable Tab Row for Categories
                PrimaryScrollableTabRow(
                    selectedTabIndex = pagerState.currentPage,
                    edgePadding = 8.dp,
                    containerColor = MaterialTheme.colorScheme.surface,
                    divider = { HorizontalDivider() }
                ) {
                    data.forEachIndexed { index, categoryData ->
                        Tab(
                            selected = pagerState.currentPage == index,
                            onClick = { coroutineScope.launch { pagerState.animateScrollToPage(index) } },
                            text = {
                                Text(
                                    categoryData.title,
                                    fontWeight = if (pagerState.currentPage == index) FontWeight.Bold else FontWeight.Normal
                                )
                            }
                        )
                    }
                }

                HorizontalPager(state = pagerState, modifier = Modifier.weight(1f)) { page ->
                    val pageData = data[page]

                    if (pageData.category == HelpTab.ABOUT) {
                        // Custom Kotlin About Screen UI
                        AboutTabContent(api)
                    } else {
                        // Dynamic Rust-backed Documentation
                        LazyColumn(
                            modifier = Modifier.fillMaxSize(),
                            contentPadding = PaddingValues(16.dp),
                            verticalArrangement = Arrangement.spacedBy(16.dp)
                        ) {
                            items(pageData.sections) { section ->
                                Card(
                                    colors = CardDefaults.cardColors(
                                        containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(
                                            alpha = 0.5f
                                        )
                                    ),
                                    modifier = Modifier.fillMaxWidth()
                                ) {
                                    Column(Modifier.padding(16.dp)) {
                                        Text(
                                            text = section.title,
                                            fontWeight = FontWeight.Bold,
                                            color = MaterialTheme.colorScheme.primary,
                                            fontSize = 18.sp,
                                            modifier = Modifier.padding(bottom = 12.dp)
                                        )
                                        HorizontalDivider(color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.2f))
                                        Spacer(Modifier.height(12.dp))

                                        section.items.forEach { item ->
                                            HelpRow(item)
                                            if (item != section.items.last()) Spacer(Modifier.height(8.dp))
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
fun HelpRow(item: MobileHelpItem) {
    Column(modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
        Box(
            modifier = Modifier
                .background(MaterialTheme.colorScheme.primaryContainer, RoundedCornerShape(6.dp))
                .padding(horizontal = 8.dp, vertical = 4.dp),
        ) {
            Text(
                item.keys,
                fontSize = 14.sp,
                fontFamily = FontFamily.Monospace,
                color = MaterialTheme.colorScheme.onPrimaryContainer,
            )
        }
        Spacer(Modifier.height(6.dp))
        Text(item.desc, fontSize = 15.sp, modifier = Modifier.padding(start = 4.dp))
        if (item.example.isNotEmpty()) {
            val eg = stringResource(R.string.eg)
            Text(
                "$eg ${item.example}",
                fontSize = 13.sp,
                color = Color.Gray,
                fontFamily = FontFamily.Monospace,
                modifier = Modifier.padding(start = 4.dp, top = 2.dp),
            )
        }
    }
}

@Composable
fun AboutTabContent(api: CfaitMobile) {
    val context = LocalContext.current
    fun openUrl(url: String) {
        try {
            val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url))
            context.startActivity(intent)
        } catch (e: Exception) {
        }
    }

    val versionInfo = remember { api.getVersionInfo() }

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp)
    ) {
        item {
            Card(colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f))) {
                Column(Modifier.padding(16.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(bottom = 12.dp)) {
                        NfIcon(NfIcons.HEART_HAND, 20.sp, Color(0xFFE57373))
                        Spacer(Modifier.width(8.dp))
                        Text(
                            stringResource(R.string.support_card_title),
                            fontWeight = FontWeight.Bold,
                            fontSize = 18.sp
                        )
                    }
                    HorizontalDivider(color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.2f))
                    Spacer(Modifier.height(8.dp))

                    DonationRow(
                        NfIcons.CREDIT_CARD,
                        "Liberapay",
                        "https://liberapay.com/trougnouf"
                    ) { openUrl("https://liberapay.com/trougnouf") }
                    DonationRow(
                        NfIcons.CREDIT_CARD,
                        "Ko-fi",
                        "https://ko-fi.com/trougnouf"
                    ) { openUrl("https://ko-fi.com/trougnouf") }
                    DonationRow(NfIcons.BANK, "Bank (SEPA)", "BE77 9731 6116 6342", isCopy = true)
                    DonationRow(NfIcons.BITCOIN, "Bitcoin", "bc1qc3z9ctv34v0ufxwpmq875r89umnt6ggeclp979", isCopy = true)
                }
            }
        }
        item {
            Column(modifier = Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                Text(
                    stringResource(R.string.about_version, versionInfo.version, versionInfo.commit) + " • GPL3",
                    color = Color.Gray,
                    modifier = Modifier.clickable {
                        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        val clip = ClipData.newPlainText("version", "${versionInfo.version} (${versionInfo.commit})")
                        clipboard.setPrimaryClip(clip)
                        showToast(context, context.getString(R.string.copied_to_clipboard), Toast.LENGTH_SHORT)
                    }
                )
                Text("Trougnouf (Benoit Brummer)", color = Color.Gray)
                Text(
                    "https://git.disroot.org/trougnouf/cfait",
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.clickable { openUrl("https://git.disroot.org/trougnouf/cfait") })
            }
        }
    }
}

@Composable
fun DonationRow(icon: String, name: String, value: String, isCopy: Boolean = false, onClick: () -> Unit = {}) {
    val context = LocalContext.current
    Row(
        modifier = Modifier.fillMaxWidth().clickable {
            if (isCopy) {
                val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                val clip = ClipData.newPlainText("Donation Address", value)
                clipboard.setPrimaryClip(clip)
                showToast(
                    context,
                    context.getString(R.string.copied_to_clipboard),
                    Toast.LENGTH_SHORT
                )
            } else {
                onClick()
            }
        }.padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        NfIcon(icon, 18.sp, Color.Gray)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(name, fontSize = 15.sp)
            Text(value, color = Color.Gray, fontSize = 12.sp, maxLines = 1)
        }
        if (!isCopy) NfIcon(NfIcons.EXTERNAL_LINK, 16.sp, Color.Gray)
        else NfIcon(NfIcons.COPY, 16.sp, Color.Gray)
    }
}
