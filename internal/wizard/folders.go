// The folder chooser of the setup page: what is inside a folder on this computer. A browser can't tell a page
// where a folder is, so the page asks here.
package wizard

import (
	"net/http"
	"os"
	"path/filepath"
	"runtime"
	"sort"
	"strings"

	"mediastack/internal/core"
)

// handleFolders lists the folders inside ?path=, or the drives when it is empty.
func (s *Server) handleFolders(w http.ResponseWriter, r *http.Request) {
	path := strings.TrimSpace(r.URL.Query().Get("path"))
	if path == "" {
		writeJSON(w, 200, core.M{"path": "", "up": "", "folders": drives()})
		return
	}
	if !filepath.IsAbs(path) {
		writeJSON(w, 400, core.M{"error": "That isn't a full folder path."})
		return
	}
	path = filepath.Clean(path)
	inside, err := os.ReadDir(path)
	if err != nil {
		writeJSON(w, 404, core.M{"error": "This folder can't be opened."})
		return
	}
	up := filepath.Dir(path)
	if up == path { // the top of a drive: back to the list of drives
		up = ""
	}
	writeJSON(w, 200, core.M{"path": path, "up": up, "folders": visible(path, inside)})
}

// visible keeps the folders a person would choose: no files, nothing hidden or of the system.
func visible(path string, inside []os.DirEntry) []core.M {
	list := []core.M{}
	for _, one := range inside {
		name := one.Name()
		if strings.HasPrefix(name, ".") || strings.HasPrefix(name, "$") || name == "System Volume Information" {
			continue
		}
		full := filepath.Join(path, name)
		if info, err := os.Stat(full); err == nil && info.IsDir() { // follows links to folders
			list = append(list, core.M{"name": name, "path": full})
		}
	}
	sort.Slice(list, func(a, b int) bool {
		return strings.ToLower(list[a]["name"].(string)) < strings.ToLower(list[b]["name"].(string))
	})
	return list
}

func drives() []core.M {
	if runtime.GOOS != "windows" {
		return []core.M{{"name": "/", "path": "/"}}
	}
	list := []core.M{}
	for letter := 'A'; letter <= 'Z'; letter++ {
		drive := string(letter) + `:\`
		if _, err := os.Stat(drive); err == nil {
			list = append(list, core.M{"name": drive, "path": drive})
		}
	}
	return list
}
