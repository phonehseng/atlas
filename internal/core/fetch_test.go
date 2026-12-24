package core

import (
	"archive/zip"
	"os"
	"path/filepath"
	"testing"
)

// Zips made by Windows PowerShell (Compress-Archive) use backslashes, folders included ("top\sub\").
func TestUnzipBackslashFolders(t *testing.T) {
	dir := t.TempDir()
	src := filepath.Join(dir, "a.zip")
	f, _ := os.Create(src)
	w := zip.NewWriter(f)
	for _, name := range []string{`Top\app.exe`, `Top\_internal\lib\`, `Top\_internal\lib\x.pyd`} {
		e, _ := w.Create(name)
		if name[len(name)-1] != '\\' {
			e.Write([]byte("data"))
		}
	}
	w.Close()
	f.Close()
	if top, _ := ZipTopFolder(src); top != "Top" {
		t.Errorf("top folder %q", top)
	}
	out := filepath.Join(dir, "out")
	if err := Unzip(src, out, 1); err != nil {
		t.Fatal(err)
	}
	if b, err := os.ReadFile(filepath.Join(out, "_internal", "lib", "x.pyd")); err != nil || string(b) != "data" {
		t.Errorf("x.pyd: %v", err)
	}
}
