package com.goget.desktop

import android.app.Activity
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin

@InvokeArg
class SetActiveArgs {
  var active: Boolean = false
  var text: String? = null
}

/** Called from Rust (lib.rs, `keepalive`) whenever transfers start or all of them end. */
@TauriPlugin
class KeepAlivePlugin(private val activity: Activity) : Plugin(activity) {
  @Command
  fun setActive(invoke: Invoke) {
    val args = invoke.parseArgs(SetActiveArgs::class.java)
    val ctx = activity.applicationContext
    if (args.active) TransferService.start(ctx, args.text ?: "Идёт передача файлов") else TransferService.stop(ctx)
    invoke.resolve()
  }
}
