package com.goget.desktop

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.net.HttpURLConnection
import java.net.Authenticator
import java.net.InetSocketAddress
import java.net.PasswordAuthentication
import java.net.Proxy
import java.net.URL
import java.net.URLDecoder

@InvokeArg
class SetActiveArgs {
  var active: Boolean = false
  var text: String? = null
}

@InvokeArg
class DownloadArgs {
  lateinit var url: String
  /** File name inside the app cache directory. */
  lateinit var name: String
  /** Optional HTTP proxy ("use the proxy for updates" in Settings). */
  var proxyHost: String? = null
  var proxyPort: Int? = null
  var proxyUser: String? = null
  var proxyPass: String? = null
}

/**
 * Called from Rust (lib.rs / keepalive.rs):
 *  - setActive: foreground service while transfers run;
 *  - download: fetch an update file over HTTPS with the system TLS stack into the app cache.
 *    Rust verifies the signature before anything is installed.
 */
@InvokeArg
class InstallArgs {
  /** APK inside the app cache (already signature-checked by Rust). */
  lateinit var path: String
}

@TauriPlugin
class KeepAlivePlugin(private val activity: Activity) : Plugin(activity) {
  @Command
  fun setActive(invoke: Invoke) {
    val args = invoke.parseArgs(SetActiveArgs::class.java)
    val ctx = activity.applicationContext
    if (args.active) TransferService.start(ctx, args.text ?: "Идёт передача файлов") else TransferService.stop(ctx)
    invoke.resolve()
  }

  @Command
  fun download(invoke: Invoke) {
    val args = invoke.parseArgs(DownloadArgs::class.java)
    Thread {
      try {
        if (!args.url.startsWith("https://")) throw IllegalArgumentException("only https")
        val safe = args.name.replace(Regex("[^A-Za-z0-9._-]"), "_")
        val dir = File(activity.cacheDir, "updates").apply { mkdirs() }
        val out = File(dir, safe)
        val host = args.proxyHost
        val proxy = if (host != null && args.proxyPort != null)
          Proxy(Proxy.Type.HTTP, InetSocketAddress.createUnresolved(host, args.proxyPort!!))
        else Proxy.NO_PROXY
        val user = args.proxyUser
        if (proxy != Proxy.NO_PROXY && user != null) {
          // HTTPS through a proxy = CONNECT tunnel; allow Basic auth for it.
          System.setProperty("jdk.http.auth.tunneling.disabledSchemes", "")
          val u = URLDecoder.decode(user, "UTF-8")
          val p = URLDecoder.decode(args.proxyPass ?: "", "UTF-8").toCharArray()
          Authenticator.setDefault(object : Authenticator() {
            override fun getPasswordAuthentication(): PasswordAuthentication? =
              if (requestorType == Authenticator.RequestorType.PROXY) PasswordAuthentication(u, p) else null
          })
        }
        var url = URL(args.url)
        var conn: HttpURLConnection
        var hops = 0
        while (true) {
          conn = url.openConnection(proxy) as HttpURLConnection
          conn.instanceFollowRedirects = false
          conn.connectTimeout = 15000
          conn.readTimeout = 30000
          conn.setRequestProperty("User-Agent", "GoGet-updater")
          val code = conn.responseCode
          if (code in 300..399 && hops < 5) {
            val next = URL(url, conn.getHeaderField("Location"))
            if (next.protocol != "https") throw IllegalStateException("redirect to non-https")
            conn.disconnect()
            url = next
            hops++
            continue
          }
          if (code != 200) throw IllegalStateException("HTTP $code")
          break
        }
        conn.inputStream.use { input -> out.outputStream().use { input.copyTo(it) } }
        conn.disconnect()
        val res = JSObject()
        res.put("path", out.absolutePath)
        invoke.resolve(res)
      } catch (e: Exception) {
        invoke.reject(e.message ?: e.toString())
      }
    }.start()
  }

  /**
   * Open the system package installer for a downloaded update. Without the "install unknown
   * apps" permission, opens that settings screen instead and resolves {needsPermission: true}.
   */
  @Command
  fun installApk(invoke: Invoke) {
    val args = invoke.parseArgs(InstallArgs::class.java)
    try {
      val ctx = activity.applicationContext
      val res = JSObject()
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && !ctx.packageManager.canRequestPackageInstalls()) {
        val i = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + ctx.packageName))
        i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        activity.startActivity(i)
        res.put("needsPermission", true)
        invoke.resolve(res)
        return
      }
      val file = File(args.path)
      if (!file.canonicalPath.startsWith(ctx.cacheDir.canonicalPath)) throw IllegalArgumentException("not an update file")
      val uri = FileProvider.getUriForFile(ctx, ctx.packageName + ".fileprovider", file)
      val i = Intent(Intent.ACTION_VIEW)
      i.setDataAndType(uri, "application/vnd.android.package-archive")
      i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
      activity.startActivity(i)
      res.put("needsPermission", false)
      invoke.resolve(res)
    } catch (e: Exception) {
      invoke.reject(e.message ?: e.toString())
    }
  }
}
