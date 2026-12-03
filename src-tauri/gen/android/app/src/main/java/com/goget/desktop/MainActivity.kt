package com.goget.desktop

import android.content.Context
import android.net.wifi.WifiManager
import android.os.Bundle
import androidx.activity.enableEdgeToEdge

class MainActivity : TauriActivity() {
  // mDNS (LAN discovery) needs multicast packets, which Android drops unless a lock is held.
  private var multicast: WifiManager.MulticastLock? = null

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    try {
      val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
      multicast = wm.createMulticastLock("goget-mdns").apply {
        setReferenceCounted(false)
        acquire()
      }
    } catch (e: Exception) {
      // No Wi-Fi hardware (emulator/TV) — LAN discovery simply stays off.
    }
  }

  override fun onDestroy() {
    multicast?.let { if (it.isHeld) it.release() }
    multicast = null
    super.onDestroy()
  }
}
