package com.rubymatrix.xionanything

import android.graphics.Color
import android.os.Bundle
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

// The launcher (ui/mobile.html in a WebView). The system bars are drawn over the app's own dark
// background with light icons, and the page is kept inside them: the content view is padded by the
// bars and any display cutout, so nothing (the tab bar, a sheet's buttons) sits under them. Android 15
// draws apps edge to edge whatever they ask, so this is the way to keep the page clear of them.
class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge(
      statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
      navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
    )
    super.onCreate(savedInstanceState)
    window.decorView.setBackgroundColor(BACKGROUND)
    val content = findViewById<android.view.View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
      // the keyboard: the page shrinks above it (its own inset when it is up)
      val ime = insets.getInsets(WindowInsetsCompat.Type.ime())
      view.setPadding(bars.left, bars.top, bars.right, maxOf(bars.bottom, ime.bottom))
      WindowInsetsCompat.CONSUMED
    }
  }

  companion object {
    /** ui/mobile.css's --bg */
    val BACKGROUND = Color.rgb(0x0b, 0x0f, 0x14)
  }
}
