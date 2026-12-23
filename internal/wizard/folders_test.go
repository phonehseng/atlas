// Tests for the folder chooser of the setup page.
package wizard

import (
	"os"
	"path/filepath"
	"testing"
)

func TestVisibleFolders(t *testing.T) {
	dir := t.TempDir()
	for _, name := range []string{"shows", "Movies", ".hidden", "$RECYCLE.BIN"} {
		if err := os.Mkdir(filepath.Join(dir, name), 0o755); err != nil {
			t.Fatal(err)
		}
	}
	os.WriteFile(filepath.Join(dir, "file.txt"), nil, 0o644)
	inside, _ := os.ReadDir(dir)
	list := visible(dir, inside)
	if len(list) != 2 || list[0]["name"] != "Movies" || list[1]["name"] != "shows" {
		t.Fatalf("got %v", list)
	}
}
