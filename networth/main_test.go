package main

import (
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	skycrypttypes "github.com/SkyCryptWebsite/SkyCrypt-Types"
)

func TestParseRequest(t *testing.T) {
	valid := `{"member":{"currencies":{"coin_purse":10}},"museum":null,"bank":5,"force":true}`
	in, err := parseRequest(strings.NewReader(valid))
	if err != nil {
		t.Fatalf("valid request rejected: %v", err)
	}
	if in.museum != nil || in.bank != 5 || !in.force || in.member.Currencies.CoinPurse != 10 {
		t.Fatalf("unexpected parsed input: %+v", in)
	}

	withMuseum := `{"member":{},"museum":{"value":42}}`
	in, err = parseRequest(strings.NewReader(withMuseum))
	if err != nil || in.museum == nil || in.museum.Value != 42 {
		t.Fatalf("museum not parsed: %+v, %v", in.museum, err)
	}

	rejected := map[string]string{
		"not JSON":          `{"member":`,
		"missing member":    `{"bank":1}`,
		"null member":       `{"member":null}`,
		"negative bank":     `{"member":{},"bank":-1}`,
		"member not object": `{"member":[1,2]}`,
		"museum not object": `{"member":{},"museum":"x"}`,
	}
	for name, body := range rejected {
		if _, err := parseRequest(strings.NewReader(body)); err == nil {
			t.Errorf("%s: expected an error", name)
		}
	}
}

func TestHandlerRejectsInvalidBodyBeforeFetching(t *testing.T) {
	recorder := httptest.NewRecorder()
	request := httptest.NewRequest(http.MethodPost, "/networth", strings.NewReader(`{"bank":1}`))
	networthHandler(recorder, request)
	if recorder.Code != http.StatusBadRequest {
		t.Fatalf("status = %d, want %d", recorder.Code, http.StatusBadRequest)
	}
}

func TestLabelMarksFraggedAndHighStars(t *testing.T) {
	item := func(id string, stars any) *skycrypttypes.Item {
		return &skycrypttypes.Item{Tag: &skycrypttypes.Tag{ExtraAttributes: &skycrypttypes.ExtraAttributes{
			Id: id, UpgradeLevel: stars,
		}}}
	}
	cases := []struct {
		name string
		item *skycrypttypes.Item
		want string
	}{
		{"Bonzo's Staff", item("STARRED_BONZO_STAFF", nil), "Bonzo's Staff (fragged)"},
		{"Hellfire Rod ✪✪✪✪✪", item("HELLFIRE_ROD", int32(8)), "Hellfire Rod ✪✪✪✪✪ (stars 8)"},
		{"Hyperion ✪✪✪✪✪➌", item("HYPERION", int32(8)), "Hyperion ✪✪✪✪✪➌"},
		{"Hyperion ✪✪✪✪✪", item("HYPERION", int32(5)), "Hyperion ✪✪✪✪✪"},
		{"Wheat", nil, "Wheat"},
	}
	for _, c := range cases {
		if got := label(c.name, c.item); got != c.want {
			t.Errorf("label(%q) = %q, want %q", c.name, got, c.want)
		}
	}
}

func TestWithinGivesUpOnSlowOrFailedFetches(t *testing.T) {
	if value, ok := within(time.Second, func() (int, error) { return 7, nil }); !ok || value != 7 {
		t.Fatalf("fast fetch: %d, %v", value, ok)
	}
	if _, ok := within(time.Second, func() (int, error) { return 0, errors.New("down") }); ok {
		t.Fatal("failed fetch reported as fresh")
	}
	release := make(chan struct{})
	defer close(release)
	slow := func() (int, error) { <-release; return 1, nil }
	if _, ok := within(time.Millisecond, slow); ok {
		t.Fatal("slow fetch reported as fresh")
	}
}
