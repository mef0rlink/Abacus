package com.abacus.app

import android.Manifest
import android.content.pm.PackageManager
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertFalse
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class NoNetworkPermissionTest {
    @Test
    @Suppress("DEPRECATION")
    fun packageDoesNotRequestAnyNetworkPermission() {
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        val info = context.packageManager.getPackageInfo(
            context.packageName,
            PackageManager.GET_PERMISSIONS,
        )
        val requested = info.requestedPermissions?.toSet().orEmpty()
        assertFalse(
            "Manifest must never request INTERNET",
            Manifest.permission.INTERNET in requested,
        )
        assertFalse(
            "Manifest must never request ACCESS_NETWORK_STATE",
            Manifest.permission.ACCESS_NETWORK_STATE in requested,
        )
    }
}
