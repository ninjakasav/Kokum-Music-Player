package io.github.ninjakasav.kokum;

import android.app.Activity;
import android.os.Bundle;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ArrayAdapter;
import android.widget.ListView;
import android.widget.TextView;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.util.stream.Collectors;

/** The licenses of everything in Kokum. They are long, so only the paragraphs on the screen are laid out. */
public class LicensesActivity extends Activity {
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        String[] paragraphs;
        try (BufferedReader file = new BufferedReader(
                new InputStreamReader(getAssets().open("licenses.txt"), StandardCharsets.UTF_8))) {
            paragraphs = file.lines().collect(Collectors.joining("\n")).split("\\n{2,}");
        } catch (IOException e) {
            paragraphs = new String[] {"They can't be read: " + e.getMessage()};
        }
        ListView list = new ListView(this);
        list.setAdapter(new ArrayAdapter<String>(this, android.R.layout.simple_list_item_1, paragraphs) {
            @Override
            public View getView(int at, View old, ViewGroup parent) {
                TextView text = (TextView) super.getView(at, old, parent);
                text.setTextSize(12);
                text.setMinHeight(0);
                return text;
            }
        });
        list.setDivider(null);
        list.setSelector(android.R.color.transparent);
        // Not below the system's bars.
        list.setFitsSystemWindows(true);
        setContentView(list);
    }
}
