package com.abacus.app.features.categories

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.abacus.app.components.AbacusCard
import com.abacus.app.components.ErrorStateView
import com.abacus.app.components.LoadingStateView
import com.abacus.app.components.LockedStateView
import com.abacus.app.components.SectionCard
import com.abacus.app.theme.CategoryIcons
import com.abacus.app.theme.LocalAbacusTheme
import com.abacus.core.application.CategoryRow
import com.abacus.core.application.ViewState
import kotlinx.coroutines.launch

@Composable
fun CategoriesScreen(
    model: CategoriesViewModel,
    modifier: Modifier = Modifier,
) {
    val state by model.state.collectAsState()
    val newCategoryName by model.newCategoryName.collectAsState()
    val isSaving by model.isSaving.collectAsState()
    val errorMessage by model.errorMessage.collectAsState()
    val scope = rememberCoroutineScope()

    var renameTarget by remember { mutableStateOf<CategoryRow?>(null) }

    when (val current = state) {
        ViewState.Locked -> LockedStateView(
            message = "解锁后可查看分类",
            tag = "categories.locked",
            modifier = modifier,
        )
        ViewState.Loading -> LoadingStateView(modifier = modifier)
        is ViewState.Error -> ErrorStateView(
            error = current.error,
            onRetry = { scope.launch { model.load() } },
            modifier = modifier,
        )
        ViewState.Empty, is ViewState.Content -> {
            val categories = current.contentOrNull.orEmpty()
            CategoriesContent(
                categories = categories,
                newCategoryName = newCategoryName,
                isSaving = isSaving,
                errorMessage = errorMessage,
                onNameChange = { model.updateNewCategoryName(it) },
                onAdd = { scope.launch { model.addCategory() } },
                onStartRename = {
                    model.clearError()
                    renameTarget = it
                },
                onDelete = { cat -> scope.launch { model.deleteCategory(cat.id) } },
                modifier = modifier,
            )
        }
    }

    renameTarget?.let { target ->
        RenameCategoryDialog(
            category = target,
            model = model,
            onDismiss = {
                model.clearError()
                renameTarget = null
            },
        )
    }
}

@Composable
private fun CategoriesContent(
    categories: List<CategoryRow>,
    newCategoryName: String,
    isSaving: Boolean,
    errorMessage: String?,
    onNameChange: (String) -> Unit,
    onAdd: () -> Unit,
    onStartRename: (CategoryRow) -> Unit,
    onDelete: (CategoryRow) -> Unit,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val fieldColors = OutlinedTextFieldDefaults.colors(
        focusedTextColor = theme.primaryText,
        unfocusedTextColor = theme.primaryText,
        focusedBorderColor = theme.focusRing,
        unfocusedBorderColor = theme.divider,
        focusedContainerColor = theme.elevatedSurface,
        unfocusedContainerColor = theme.elevatedSurface,
        cursorColor = theme.accent,
    )

    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .background(theme.background)
            .testTag("categories.content"),
        contentAlignment = Alignment.TopCenter,
    ) {
        LazyColumn(
            modifier = Modifier
                .widthIn(max = theme.layout.contentMaxWidth)
                .fillMaxSize()
                .testTag("categories.list"),
            contentPadding = PaddingValues(
                start = theme.layout.pagePadding,
                top = theme.layout.pagePadding,
                end = theme.layout.pagePadding,
                bottom = theme.layout.pagePadding + 80.dp,
            ),
            verticalArrangement = Arrangement.spacedBy(theme.layout.cardSpacing),
        ) {
            item(key = "header") {
                Text(
                    text = "分类管理",
                    style = theme.typography.pageTitle,
                    color = theme.primaryText,
                    modifier = Modifier.semantics { heading() },
                )
            }

            item(key = "addCard") {
                SectionCard(title = "新增分类") {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                    ) {
                        OutlinedTextField(
                            value = newCategoryName,
                            onValueChange = onNameChange,
                            placeholder = { Text("分类名称", color = theme.tertiaryText) },
                            singleLine = true,
                            colors = fieldColors,
                            modifier = Modifier
                                .weight(1f)
                                .testTag("categories.newName"),
                        )
                        Button(
                            onClick = onAdd,
                            enabled = !isSaving,
                            colors = ButtonDefaults.buttonColors(
                                containerColor = theme.accent,
                                contentColor = theme.onAccent,
                            ),
                            modifier = Modifier.testTag("categories.add"),
                        ) {
                            Text("添加")
                        }
                    }
                    if (errorMessage != null) {
                        Spacer(modifier = Modifier.height(theme.spacing.xs))
                        Text(
                            text = errorMessage,
                            style = theme.typography.caption,
                            color = theme.expense,
                            modifier = Modifier.testTag("categories.error"),
                        )
                    }
                }
            }

            item(key = "list") {
                AbacusCard(contentPadding = 0.dp) {
                    if (categories.isEmpty()) {
                        Column(modifier = Modifier.fillMaxWidth()) {
                            Text(
                                text = "暂无分类",
                                style = theme.typography.body,
                                color = theme.secondaryText,
                            )
                        }
                    } else {
                        categories.forEachIndexed { index, category ->
                            CategoryItemRow(
                                category = category,
                                onRename = { onStartRename(category) },
                                onDelete = { onDelete(category) },
                            )
                            if (index < categories.lastIndex) {
                                HorizontalDivider(color = theme.divider.copy(alpha = 0.55f))
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun CategoryItemRow(
    category: CategoryRow,
    onRename: () -> Unit,
    onDelete: () -> Unit,
) {
    val theme = LocalAbacusTheme.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = theme.layout.cardPadding, vertical = theme.spacing.sm)
            .testTag("categories.row.${category.id}"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            painter = painterResource(id = CategoryIcons.drawableFor(category.icon)),
            contentDescription = null,
            tint = theme.accent,
            modifier = Modifier.size(20.dp),
        )
        Spacer(modifier = Modifier.width(theme.spacing.md))
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = category.name,
                style = theme.typography.body,
                color = theme.primaryText,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = "${category.transactionCount} 笔历史账目",
                style = theme.typography.caption,
                color = theme.secondaryText,
            )
        }
        OutlinedButton(
            onClick = onRename,
            border = BorderStroke(1.dp, theme.divider),
            contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
            modifier = Modifier.testTag("categories.rename.${category.id}"),
        ) {
            Text("改名", color = theme.secondaryText)
        }
        Spacer(modifier = Modifier.width(theme.spacing.xs))
        OutlinedButton(
            onClick = onDelete,
            border = BorderStroke(1.dp, theme.expense.copy(alpha = 0.6f)),
            contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
            modifier = Modifier.testTag("categories.delete.${category.id}"),
        ) {
            Text("删除", color = theme.expense)
        }
    }
}

@Composable
private fun RenameCategoryDialog(
    category: CategoryRow,
    model: CategoriesViewModel,
    onDismiss: () -> Unit,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val errorMessage by model.errorMessage.collectAsState()
    var renameText by remember(category.id) { mutableStateOf(category.name) }

    val fieldColors = OutlinedTextFieldDefaults.colors(
        focusedTextColor = theme.primaryText,
        unfocusedTextColor = theme.primaryText,
        focusedBorderColor = theme.focusRing,
        unfocusedBorderColor = theme.divider,
        focusedContainerColor = theme.elevatedSurface,
        unfocusedContainerColor = theme.elevatedSurface,
        cursorColor = theme.accent,
    )

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = theme.surface,
        titleContentColor = theme.primaryText,
        textContentColor = theme.secondaryText,
        title = { Text("重命名分类", style = theme.typography.sectionTitle, color = theme.primaryText) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.sm)) {
                OutlinedTextField(
                    value = renameText,
                    onValueChange = { renameText = it },
                    label = { Text("分类名称") },
                    singleLine = true,
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("categories.renameField"),
                )
                Text(
                    text = "历史账目会保留旧名称快照。",
                    style = theme.typography.caption,
                    color = theme.secondaryText,
                )
                if (errorMessage != null) {
                    Text(
                        text = errorMessage.orEmpty(),
                        style = theme.typography.caption,
                        color = theme.expense,
                    )
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("取消", color = theme.secondaryText)
            }
        },
        confirmButton = {
            Button(
                onClick = {
                    scope.launch {
                        if (model.renameCategory(category.id, renameText)) {
                            onDismiss()
                        }
                    }
                },
                colors = ButtonDefaults.buttonColors(
                    containerColor = theme.accent,
                    contentColor = theme.onAccent,
                ),
                modifier = Modifier.testTag("categories.renameSave"),
            ) {
                Text("保存")
            }
        },
    )
}
