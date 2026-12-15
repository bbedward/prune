pluginManagement {
    repositories {
        google()
        mavenCentral()
        // Google's copy of Maven Central, for when Central answers "not found" for what it has, as it
        // does on GitHub's runners now and then.
        maven("https://maven-central.storage-download.googleapis.com/maven2/")
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
        maven("https://maven-central.storage-download.googleapis.com/maven2/")
    }
}

rootProject.name = "Prune"
include(":app")
