# The core calls these through JNI, which the shrinker can't see.
-keep class eat.prune.core.Core { *; }
-keep class eat.prune.core.EventListener { *; }
-keep class * implements eat.prune.core.EventListener { void onEvent(java.lang.String); }
