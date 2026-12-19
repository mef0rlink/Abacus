package com.abacus.app.theme

import androidx.annotation.DrawableRes
import com.abacus.app.R

/**
 * Maps preset category icon keys from `:core` to bundled lightweight Vector Drawables.
 */
object CategoryIcons {
    @DrawableRes
    fun drawableFor(iconKey: String?): Int =
        when (iconKey) {
            "fork.knife" -> R.drawable.ic_cat_food
            "tram.fill" -> R.drawable.ic_cat_transport
            "bag.fill" -> R.drawable.ic_cat_shopping
            "house.fill" -> R.drawable.ic_cat_housing
            "gamecontroller.fill" -> R.drawable.ic_cat_entertainment
            "cross.case.fill" -> R.drawable.ic_cat_medical
            "book.fill" -> R.drawable.ic_cat_education
            "airplane" -> R.drawable.ic_cat_travel
            "arrow.triangle.2.circlepath" -> R.drawable.ic_cat_subscription
            "ellipsis.circle" -> R.drawable.ic_cat_other
            else -> R.drawable.ic_nav_categories
        }
}
