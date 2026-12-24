package steps

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"mediastack/internal/core"
)

// Every step that installs something belongs to a component, and every component's needs exist.
func TestComponents(t *testing.T) {
	always := map[string]bool{"welcome": true, "folders": true, "choose": true, "account": true, "finish": true, "update": true}
	for _, s := range All {
		if !always[s.ID] && componentOf(s.ID) == "" {
			t.Errorf("step %s isn't part of any component", s.ID)
		}
	}
	for _, c := range Components {
		for _, n := range c.Needs {
			if ComponentByID(n) == nil {
				t.Errorf("%s needs unknown %s", c.ID, n)
			}
		}
		for _, s := range c.Steps {
			if Find(s) == nil {
				t.Errorf("%s names unknown step %s", c.ID, s)
			}
		}
	}
	// A component's steps' Needs must all be chosen whenever it is (so no chosen step is ever blocked).
	for _, goos := range []string{"windows", "linux"} {
		for _, c := range ComponentsFor(goos) {
			parts, _ := CloseParts([]string{c.ID}, goos)
			set := map[string]bool{}
			for _, p := range parts {
				set[p] = true
			}
			for _, sid := range c.Steps {
				for _, need := range Find(sid).Needs {
					if comp := componentOf(need); comp != "" && !set[comp] {
						t.Errorf("%s: step %s needs %s, but choosing %s doesn't add %s", goos, sid, need, c.ID, comp)
					}
				}
			}
		}
	}
}

func TestPresets(t *testing.T) {
	min, _ := CloseParts(Preset("minimal", "windows"), "windows")
	want := "download,folders,jellyfin,prowlarr,radarr,seerr,sonarr"
	if got := strings.Join(min, ","); got != want {
		t.Errorf("minimal = %s, want %s", got, want)
	}
	rec, added := CloseParts(Preset("recommended", "windows"), "windows")
	if len(added) != 0 {
		t.Errorf("recommended isn't closed under needs: %v", added)
	}
	if !strings.Contains(","+strings.Join(rec, ",")+",", ",hub,") {
		t.Errorf("recommended includes the Media Hub: %v", rec)
	}
	// Ticking Seerr pulls in what it needs, and what that needs.
	got, added := CloseParts([]string{"seerr"}, "windows")
	if !strings.Contains(strings.Join(got, ","), "prowlarr") || len(added) == 0 {
		t.Errorf("seerr closure: %v %v", got, added)
	}
}

func TestVisible(t *testing.T) {
	st := core.New(t.TempDir())
	st.OS = "windows"
	if !Visible(st, Find("lidarr")) {
		t.Error("before choosing, every step shows")
	}
	if Visible(st, Find("update")) {
		t.Error("update shows only once something is installed")
	}
	parts, _ := CloseParts(Preset("minimal", "windows"), "windows")
	st.SetParts(parts)
	for id, want := range map[string]bool{"jellyfin": true, "seerr": true, "qbittorrent": true, "vpn": true, "hub": false,
		"lidarr": false, "recyclarr": false, "remote": true, "finish": true, "choose": true} {
		if Visible(st, Find(id)) != want {
			t.Errorf("minimal: %s visible = %v", id, !want)
		}
	}
	st.OS = "linux"
	if Visible(st, Find("remote")) {
		t.Error("linux minimal: no Tailscale step")
	}
}

// a stack set up with atlas 1.x still opens: the old part is left out of the choice, the media hub is the dashboard, and
// what is installed stays in the list and on the disk
func TestStackWithOldAtlas(t *testing.T) {
	root := t.TempDir()
	saved := `{"version":1,"os":"windows","root":"","name":"Media Stack Test","parts":["folders","hub","jellyfin","marquee","mediasorter"],
		"deployed":{"jellyfin":"10.11","marquee":"1.6.0","hub":"1.5.0"},
		"steps":{"marquee":{"status":"done"},"hub":{"status":"done"},"jellyfin":{"status":"done"}}}`
	program := filepath.Join(root, "apps", "Atlas", "Atlas.exe")
	os.MkdirAll(filepath.Dir(program), 0o755)
	os.WriteFile(program, []byte("x"), 0o644)
	os.WriteFile(core.File(root), []byte(saved), 0o600)
	st, err := core.Load(root)
	if err != nil {
		t.Fatal(err)
	}
	st.Root, st.OS = root, "windows"
	for _, id := range CurrentParts(st) {
		if ComponentByID(id) == nil {
			t.Errorf("%s is still offered", id)
		}
	}
	for _, s := range All {
		if Visible(st, s) && s.ID == oldApp {
			t.Error("the old step is still shown")
		}
	}
	if !Visible(st, Find("hub")) || !Visible(st, Find("update")) {
		t.Error("the hub and the update belong to this stack")
	}
	if !HasInstall(st) || len(Addresses(st)) != 2 {
		t.Errorf("addresses: %v", Addresses(st))
	}
	if err := WriteAppConfig(st); err != nil {
		t.Error(err)
	}
	if fw := FirewallScript(st); strings.Contains(fw, "Atlas") || strings.Contains(fw, "Marquee") {
		t.Errorf("a rule of the old app is touched:\n%s", fw)
	}
	if !dropOldApp(st) || st.Picked(oldApp) || !st.Picked("hub") {
		t.Errorf("the choice is now %v", st.Parts)
	}
	if dropOldApp(st) {
		t.Error("it is only said once")
	}
	if !st.IsDeployed(oldApp) || !fileExists(program) {
		t.Error("something of the old app was removed")
	}
}

func TestTailscaleCommands(t *testing.T) {
	s := TailscaleMSIScript(`D:\Stack Test\downloads-cache\tailscale-setup-1.104.2-amd64.msi`, `D:\Stack Test\logs\tailscale-install.log`)
	for _, want := range []string{"Start-Process -FilePath msiexec.exe",
		`'/i "D:\Stack Test\downloads-cache\tailscale-setup-1.104.2-amd64.msi" /qn /norestart /l*v "D:\Stack Test\logs\tailscale-install.log"'`,
		"-Wait -PassThru", "-ne 3010"} {
		if !strings.Contains(s, want) {
			t.Errorf("MSI script lacks %q:\n%s", want, s)
		}
	}
	if TailscaleMSIURL() != "https://pkgs.tailscale.com/stable/tailscale-setup-1.104.2-amd64.msi" {
		t.Error(TailscaleMSIURL())
	}
	st := core.New(`D:\StackTest`)
	st.OS, st.Name = "windows", "Media Stack Test"
	st.Deployed["hub"] = "x"
	fw := FirewallScript(st)
	want := `New-NetFirewallRule -DisplayName 'Media Stack Test - Media Hub' -Direction Inbound -Protocol TCP -LocalPort 8585 -Action Allow -Profile Private`
	if !strings.Contains(fw, want) {
		t.Errorf("firewall script:\n%s\nwant line:\n%s", fw, want)
	}
}

// The real download of the pinned MSI (size + SHA-256). Network: run with MEDIASTACK_NET_TESTS=1.
func TestTailscaleMSIDownload(t *testing.T) {
	if os.Getenv("MEDIASTACK_NET_TESTS") == "" {
		t.Skip("set MEDIASTACK_NET_TESTS=1")
	}
	j := core.NewJob("test", os.Stderr)
	file, err := DownloadTailscaleMSI(context.Background(), j, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	t.Logf("verified %s", file)
}

// opened from atlas, the wizard starts with what atlas downloads with
func TestOpenedByAtlas(t *testing.T) {
	ForAtlas = true
	defer func() { ForAtlas = false }()
	picked := map[string]bool{}
	for _, id := range CurrentParts(&core.Stack{OS: "windows"}) {
		picked[id] = true
	}
	for _, id := range []string{"download", "prowlarr", "sonarr", "radarr"} {
		if !picked[id] {
			t.Errorf("%s is not selected", id)
		}
	}
	for _, id := range []string{"seerr", "lidarr"} {
		if picked[id] {
			t.Errorf("%s is selected", id)
		}
	}
	t.Log(picked)
	// the vpn is set up in atlas, for downloads only, so no vpn app has to be connected here
	c := &Ctx{St: &core.Stack{OS: "windows"}}
	if f := vpnFields(c)[0]; f.Default != "atlas" || f.Options[0].Value != "atlas" {
		t.Errorf("the vpn step starts with %v", f)
	}
}
