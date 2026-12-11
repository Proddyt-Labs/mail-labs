// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
// Paparazzi draws the screenshot tests and is never part of the app. The release build passes
// -Pmailcraft.release=true and then neither resolves nor applies it (v0.17.0 failed on resolving
// this test-only alpha); every other build gets it. The version lives in the catalog.
// (buildscript comes first in this file; app/build.gradle.kts applies the plugin by id.)

buildscript {
    repositories {
        // The same content filter as settings.gradle.kts: Google's repository is for Android's
        // own tooling only (the plugin's transform-api comes from there), never Play Services.
        google {
            content {
                includeGroupByRegex("com\\.android.*")
                includeGroupByRegex("com\\.google\\.android\\.(?!gms).*")
                includeGroupByRegex("com\\.google\\.testing\\.platform.*")
                includeGroupByRegex("androidx.*")
            }
        }
        mavenCentral()
    }
    dependencies {
        val screenshotTests = !(findProperty("mailcraft.release") as String?).toBoolean()
        if (screenshotTests) {
            val catalog = file("gradle/libs.versions.toml").readText()
            val version = Regex("(?m)^paparazzi\\s*=\\s*\"([^\"]+)\"").find(catalog)?.groupValues?.get(1)
                ?: error("paparazzi version missing from gradle/libs.versions.toml")
            classpath("app.cash.paparazzi:app.cash.paparazzi.gradle.plugin:$version")
        }
    }
}

plugins {
    alias(libs.plugins.android.application) apply false
    alias(libs.plugins.kotlin.android) apply false
    alias(libs.plugins.kotlin.compose) apply false
    alias(libs.plugins.detekt) apply false
}
