// Drive-By Any Weapon v0.2.1 Scaleform aim reticle overlay.
// Positioned dynamically at true UI center (ui_w/2, ui_h/2) with resolution-aware scaling and
// user X/Y calibration offsets, drawn with high-contrast dark outlines so it stays readable
// against bright Leonida skies, headlights, and dark roads alike.
//
// Build: ./build.sh (needs Haxe 4); reticle.gfx is committed so building the Rust mod does not need Haxe.

import flash.display.CapsStyle;
import flash.display.Shape;
import flash.display.Sprite;
import flash.events.Event;

class Reticle extends Sprite {
	static inline var DEFAULT_CX = 960.0;
	static inline var DEFAULT_CY = 540.0;

	var ring:Shape;
	var flashRing:Shape;
	var radius:Float = 36.0;
	var style:Int = 0;
	var color:Int = 0xFFFFFF;
	var baseScale:Float = 1.0;
	var recoil:Float = 0.0;

	public function new() {
		super();
		x = DEFAULT_CX;
		y = DEFAULT_CY;

		ring = new Shape();
		addChild(ring);

		flashRing = new Shape();
		flashRing.alpha = 0.0;
		addChild(flashRing);

		redraw();
		addEventListener(Event.ENTER_FRAME, onFrame);
	}

	function drawArc(g:flash.display.Graphics, r:Float, startDeg:Float, endDeg:Float, steps:Int) {
		var s = startDeg * Math.PI / 180.0;
		var e = endDeg * Math.PI / 180.0;
		var step = (e - s) / steps;
		g.moveTo(Math.cos(s) * r, Math.sin(s) * r);
		for (i in 1...(steps + 1)) {
			var a = s + step * i;
			g.lineTo(Math.cos(a) * r, Math.sin(a) * r);
		}
	}

	function drawStyle(g:flash.display.Graphics, r:Float, strokeW:Float, col:Int, alpha:Float, dotR:Float) {
		var tickLen = Math.max(8.0, r * 0.32);
		var tickGap = Math.max(4.0, r * 0.16);

		if (style == 0) {
			// Circle + Dot
			g.lineStyle(strokeW, col, alpha, false, null, CapsStyle.NONE);
			g.drawCircle(0, 0, r);
		} else if (style == 1) {
			// Circle + Crosshair
			g.lineStyle(strokeW, col, alpha, false, null, CapsStyle.NONE);
			g.drawCircle(0, 0, r);
			// Cardinal ticks extending inward and outward from the circle
			var inner = Math.max(dotR + 3.0, r - tickGap);
			var outer = r + tickLen;
			g.moveTo(-outer, 0); g.lineTo(-inner, 0);
			g.moveTo(inner, 0);  g.lineTo(outer, 0);
			g.moveTo(0, -outer); g.lineTo(0, -inner);
			g.moveTo(0, inner);  g.lineTo(0, outer);
		} else {
			// Bracket + Dot (four 50-degree corner arcs)
			g.lineStyle(strokeW, col, alpha, false, null, CapsStyle.NONE);
			drawArc(g, r, -70, -20, 8);
			drawArc(g, r, 20, 70, 8);
			drawArc(g, r, 110, 160, 8);
			drawArc(g, r, 200, 250, 8);
		}

		// Center dot
		g.lineStyle();
		g.beginFill(col, alpha);
		g.drawCircle(0, 0, dotR);
		g.endFill();
	}

	function redraw() {
		var g = ring.graphics;
		g.clear();

		var stroke = Math.max(2.2, Math.min(3.8, radius * 0.075));
		var dot = Math.max(2.6, Math.min(4.5, radius * 0.10));

		// High-contrast dark outline pass
		drawStyle(g, radius, stroke + 2.4, 0x000000, 0.72, dot + 1.5);
		// Crisp foreground color pass
		drawStyle(g, radius, stroke, color, 0.94, dot);

		// Recoil / muzzle flash feedback ring
		var fg = flashRing.graphics;
		fg.clear();
		fg.lineStyle(stroke + 1.4, 0xFFFFFF, 0.95);
		fg.drawCircle(0, 0, radius * 0.78);
	}

	@:keep public function configure(cx:Float, cy:Float, scale:Float, r:Float, st:Int, col:Int):Bool {
		if (Math.isFinite(cx) && Math.isFinite(cy)) {
			x = cx;
			y = cy;
		}
		if (Math.isFinite(scale) && scale > 0.1 && scale < 8.0) {
			baseScale = scale;
		} else {
			baseScale = 1.0;
		}
		if (r < 8.0) r = 8.0;
		if (r > 120.0) r = 120.0;
		radius = r;
		style = st;
		color = col & 0xFFFFFF;
		var s = baseScale * (1.0 + 0.26 * recoil);
		scaleX = s;
		scaleY = s;
		redraw();
		return true;
	}

	@:keep public function pulse():Bool {
		recoil = 1.0;
		var s = baseScale * 1.26;
		scaleX = s;
		scaleY = s;
		flashRing.alpha = 0.85;
		return true;
	}

	@:keep public function setVisible(v:Bool):Bool {
		visible = v;
		return true;
	}

	function onFrame(_:Event) {
		if (recoil > 0.001) {
			recoil *= 0.76;
			if (recoil < 0.01) recoil = 0.0;
			var s = baseScale * (1.0 + 0.26 * recoil);
			scaleX = s;
			scaleY = s;
			flashRing.alpha = 0.85 * recoil;
		}
	}
}

class Main {
	static function main() {
		var r = new Reticle();
		var root:Dynamic = flash.Lib.current;
		root.addChild(r);
		root.configure = r.configure;
		root.pulse = r.pulse;
		root.setVisible = r.setVisible;
	}
}
